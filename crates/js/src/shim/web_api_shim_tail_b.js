
window.getSelection     = function() { return _lumen_selection; };
window.Range            = Range;

// ── window.getComputedStyle(element[, pseudoElt]) ────────────────────────────
// Returns a CSSStyleDeclaration-like object with resolved property values.
// CSS Variables L1 §3 (BUG-732): a `--`-prefixed name is a custom property and
// is answered from its own snapshot — the standard-property map never carried
// them, so `getPropertyValue('--x')` used to return `''` on a page whose
// cascade had resolved `--x` perfectly well.
var _lumen_style_kebab_cache = Object.create(null);
var _lumen_style_kebab_count = 0;
// camelCase → kebab-case, memoized: the Proxy `get`/`has` traps ran the regex
// on every property read (`background-color` etc.), which is an allocation per
// read even when the same handful of names is asked for over and over.
function _lumen_style_kebab(prop) {
    var k = _lumen_style_kebab_cache[prop];
    if (k === undefined) {
        k = prop.replace(/([A-Z])/g, function(m) { return '-' + m.toLowerCase(); });
        if (++_lumen_style_kebab_count > 2048) {
            _lumen_style_kebab_cache = Object.create(null);
            _lumen_style_kebab_count = 1;
        }
        _lumen_style_kebab_cache[prop] = k;
    }
    return k;
}
// The `[name, value]` list behind `getComputedStyle().length`/`item()`/
// `Symbol.iterator`: `_lumen_get_computed_style_entries` serialises the whole
// style map to JSON and the shim parses it — 0.8–1.7 ms per call on vkvideo.
// Memoize by both epochs: a DOM mutation bumps `_lumen_dom_epoch` (so the
// native, which also triggers the style flush, is not skipped while a mutation
// is pending), a style recompute bumps `_lumen_style_epoch`.
var _lumen_gcs_entries = Object.create(null);
var _lumen_gcs_entries_count = 0;
var _lumen_dom_epoch_fn = (typeof _lumen_dom_epoch === 'function') ? _lumen_dom_epoch : null;
function _lumen_style_entries(nid, pseudo) {
    var dom = _lumen_dom_epoch_fn ? _lumen_dom_epoch_fn() : -1;
    var sed = _css_style_epoch_fn ? _css_style_epoch() : -1;
    var key = nid + ':' + (pseudo || '');
    var rec = _lumen_gcs_entries[key];
    if (rec !== undefined && rec.dom === dom && rec.style === sed) return rec.list;
    var list = JSON.parse(pseudo ? _lumen_get_computed_style_pseudo_entries(nid, pseudo)
                                 : _lumen_get_computed_style_entries(nid, false));
    // BUG-1775: the same read-time url() resolution `_lumen_computed_property`
    // applies to a single property — the iteration/indexing view must not
    // disagree with getPropertyValue for `background-image`.
    for (var i = 0; i < list.length; i++) {
        if (list[i][0] === 'background-image') {
            list[i][1] = _lumen_resolve_css_urls(list[i][1]);
        }
    }
    if (_lumen_dom_epoch_fn && _css_style_epoch_fn) {
        if (++_lumen_gcs_entries_count > 2048) {
            _lumen_gcs_entries = Object.create(null);
            _lumen_gcs_entries_count = 1;
        }
        _lumen_gcs_entries[key] = { dom: dom, style: sed, list: list };
    }
    return list;
}
function _lumen_computed_property(nid, name) {
    if (nid == null) return '';
    if (name.slice(0, 2) === '--') return _lumen_get_custom_property(nid, name) || '';
    var v = _lumen_get_computed_style(nid, name) || '';
    // BUG-1775: computed `background-image` serialises its `url("…")` layers as
    // the resolved document URL with the query encoded in the document's
    // encoding (getComputedStyle of `background="?ÿ"` on a windows-1252 page
    // reads `…?%FF"`). The cascade stores the url text as written, so the
    // resolution happens at the read; it is idempotent for already-absolute
    // urls, and an empty `url("")` stays empty rather than becoming the base.
    if (name === 'background-image' || name === '-webkit-background-image') {
        v = _lumen_resolve_css_urls(v);
    }
    return v;
}
// The `url("…")` occurrences of a serialised image value, double-quoted with
// `\` and `"` escaped by the serializer (`background_layers_to_css`) — the
// only quote form that path emits.
var _LUMEN_CSS_URL_RE = /url\("((?:[^"\\]|\\.)*)"\)/g;
function _lumen_resolve_css_urls(value) {
    if (typeof value !== 'string' || value.indexOf('url("') < 0) return value;
    var base = _lumen_document_base_url();
    return value.replace(_LUMEN_CSS_URL_RE, function(m, raw) {
        if (raw === '') return m;
        var u = raw.replace(/\\(.)/g, '$1');
        var r = String(_url_resolve_doc(u, base));
        return 'url("' + r.replace(/\\/g, '\\\\').replace(/"/g, '\\"') + '")';
    });
}
// CSSOM-6 (BUG-490): normalizes the `pseudoElt` argument to one of the four
// pseudo-elements Lumen tracks a resolved style for, dropping an optional
// leading `:`/`::` and lower-casing (CSS idents are ASCII-case-insensitive
// here). Anything else — `undefined`, `""`, an unrecognized name, or a form
// requiring full CSS-syntax parsing (escapes, trailing garbage) — resolves to
// `null`, which answers from the element's own style, same as before this
// argument was wired up. Full CSSOM pseudo-element conformance (`::backdrop`,
// `::marker`, immutability, item-based blockification, nonexistent-pseudo
// resolution) is out of scope for this slice.
// CSS Pseudo-Elements L4 §3: the highlight pseudo-elements. `::selection` & co. take no
// argument and no single-colon spelling; `::highlight(<ident>)` takes exactly one `<custom-ident>`
// (case-sensitive). A string that names one of them but is not exactly one of those forms is
// ill-formed — CSSOM §2.2.1 answers an empty declaration, not the element's own style.
var _LUMEN_PSEUDO_INVALID = {};
function _lumen_normalize_highlight_pseudo(pseudoElt) {
    var m = /^::(selection|target-text|spelling-error|grammar-error)$/i.exec(pseudoElt);
    if (m) return m[1].toLowerCase();
    m = /^::highlight\(\s*(-?(?:[A-Za-z_]|[^\x00-\x7f])(?:[\w-]|[^\x00-\x7f])*)\s*\)$/i.exec(pseudoElt);
    if (m) return 'highlight(' + m[1] + ')';
    if (/^:{1,3}(selection|target-text|spelling-error|grammar-error|highlight)/i.test(pseudoElt)) return _LUMEN_PSEUDO_INVALID;
    return null;
}
function _lumen_normalize_pseudo_elt(pseudoElt) {
    if (typeof pseudoElt !== 'string' || pseudoElt.length === 0) return null;
    // CSS View Transitions L1 §6: `::view-transition` and the four functional parts, whose
    // `<custom-ident>` argument is case-sensitive. Only the document element owns the tree; a
    // part without an argument, or with `*`, names no pseudo-element.
    var vtm = /^::(view-transition(?:-group|-image-pair|-old|-new)?)(?:\(\s*([^()\s]+)\s*\))?$/i.exec(pseudoElt);
    if (vtm) {
        var vtBase = vtm[1].toLowerCase();
        if (vtBase === 'view-transition') return vtm[2] === undefined ? 'view-transition' : _LUMEN_PSEUDO_INVALID;
        return vtm[2] === undefined || vtm[2] === '*' ? _LUMEN_PSEUDO_INVALID : vtBase + '(' + vtm[2] + ')';
    }
    if (/^::view-transition/i.test(pseudoElt)) return _LUMEN_PSEUDO_INVALID;
    var hl = _lumen_normalize_highlight_pseudo(pseudoElt);
    if (hl !== null) return hl;
    var name = pseudoElt.replace(/^::?/, '').toLowerCase();
    switch (name) {
        case 'before': return 'before';
        case 'after': return 'after';
        case 'first-line': return 'first-line';
        case 'first-letter': return 'first-letter';
        // CSS Pseudo-Elements L4 §4.2 (BUG-1446): the list item's marker box.
        case 'marker': return 'marker';
        // CSS Overflow L5 scroll pseudo-elements.
        case 'scroll-marker': return 'scroll-marker';
        case 'scroll-marker-group': return 'scroll-marker-group';
        default:
            return /^scroll-button\((block-start|block-end|inline-start|inline-end|up|down|left|right)\)$/.test(name)
                ? name : null;
    }
}
window.getComputedStyle = function(element, pseudoElt) {
    _css_gen++;
    var nid = element && element.__nid__ != null ? element.__nid__ : null;
    if (nid != null) { _wa_motion_seed(nid); _wa_motion_prune(nid); _css_tr_prune(nid); }
    var pseudo = _lumen_normalize_pseudo_elt(pseudoElt);
    var illFormed = pseudo === _LUMEN_PSEUDO_INVALID;
    if (illFormed) pseudo = null;
    // The view-transition tree is answered by the View Transitions shim (UA sheet + page rules);
    // outside an active transition, or on an element that is not its scope, the pseudo does not exist.
    var vtTree = null, vtPseudo = null;
    if (pseudo && pseudo.indexOf('view-transition') === 0) {
        vtPseudo = '::' + pseudo;
        // (a property of the global object: a bare `_lumen_…` name does not reach it from here)
        if (nid != null && typeof _lumen_vt_pseudo_style === 'function') {
            vtTree = _lumen_vt_pseudo_style(pseudo, nid, true);
        }
        illFormed = vtTree === null;
        pseudo = null;
    }
    // Cache: keyed by nid, invalidated on next call (live object semantics).
    // BUG-483 ч.2: `length`/`item(i)`/`Symbol.iterator` used to be hardcoded
    // (length always 0, item() always '', no iterator at all) instead of
    // reflecting the actual per-node resolved property set — the standard
    // `for (let p of getComputedStyle(el))` idiom threw `TypeError: not
    // iterable` synchronously. `_lumen_get_computed_style_entries` is the same
    // [name, value] snapshot `computedStyleMap()` already iterates (BUG-387),
    // so this backs all three off it instead of duplicating a Rust binding.
    var entries = null;
    function resolveEntries() {
        if (entries === null) {
            entries = vtTree !== null ? Object.keys(vtTree).map(function (k) { return [k, vtTree[k]]; })
                : nid == null || illFormed ? [] : _lumen_style_entries(nid, pseudo);
        }
        return entries;
    }
    function readProp(name) {
        if (nid == null || illFormed) return '';
        if (vtTree !== null) {
            var vtBase = vtTree[name] || '';
            if (vtBase === '' || !_wa_motion_eligible(name)) return vtBase;
            // Script animations on the tree's pseudo-elements, over CSS Animations (same
            // read-time overlay as an element's).
            var vtScript = _wa_pseudo_applied(nid, vtPseudo, name.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); }));
            return vtScript !== null ? vtScript : _wa_gap_an_value(nid, name, vtBase, vtBase, vtPseudo);
        }
        if (pseudo) {
            var psScript = _wa_pseudo_applied(nid, '::' + pseudo, name.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); }));
            if (psScript !== null) return psScript;
            var psBase = _lumen_get_computed_style_pseudo(nid, pseudo, name) || '';
            // Same read-time overlay as an element's: a transition on the pseudo-element starts
            // here, on the read that first sees the change.
            return _wa_motion_eligible(name) ? _wa_motion_read(nid, '::' + pseudo, name, psBase) : psBase;
        }
        // CSS View Transitions L2 §2.4: the scope element of a running transition is `all`.
        if (name === 'view-transition-scope' && typeof _lumen_vt_scope_active === 'function'
            && _lumen_vt_scope_active(nid)) return 'all';
        var base = _lumen_computed_property(nid, name);
        // A registered custom property animates by its syntax (CSS Properties and Values §5):
        // a running CSS animation shows through the read like any other property's.
        if (name.charCodeAt(0) === 45 && name.charCodeAt(1) === 45) return _wa_custom_css_anim(nid, name, base);
        // CSS Gap Decorations L1 §4.7 + CSS Transitions L1: the snapshot holds the
        // settled value; a running transition of a rule property is applied here.
        if (_wa_gap_tr_name_re.test(name)) {
            // `currentcolor` is a used value: resolve it so colours can interpolate.
            if (/-color$/.test(name) && /currentcolor/i.test(base)) {
                base = base.replace(/currentcolor/gi, _lumen_computed_property(nid, 'color') || 'rgb(0, 0, 0)');
            }
            return _wa_gap_an_value(nid, name, base, _wa_gap_tr_value(nid, null, name, base));
        }
        // BUG-1293: every other animatable property gets the same read-time overlay,
        // so a transition/animation exists as soon as the style it reacts to is read.
        if (_wa_motion_eligible(name)) return _wa_motion_read(nid, null, name, base);
        return base;
    }
    var handler = {
        get: function(target, prop) {
            if (prop === 'getPropertyValue') {
                return function(name) {
                    return readProp(String(name));
                };
            }
            if (prop === 'length') return resolveEntries().length;
            if (prop === 'item') {
                return function(i) {
                    var list = resolveEntries();
                    return (i >= 0 && i < list.length) ? list[i][0] : '';
                };
            }
            if (prop === Symbol.iterator) {
                return function() {
                    var list = resolveEntries();
                    var i = 0;
                    return {
                        next: function() {
                            return i < list.length ? { value: list[i++][0], done: false } : { value: undefined, done: true };
                        }
                    };
                };
            }
            if (prop === 'cssText') return '';
            if (typeof prop === 'string' && !/^\d+$/.test(prop)) {
                // camelCase → kebab-case conversion for convenience. A custom
                // property is spelled `--x` on the object too, and survives the
                // conversion unchanged, so it routes through the same helper.
                if (nid != null) return readProp(_lumen_style_kebab(prop));
            }
            return undefined;
        },
        // BUG-470: without a `has` trap, `prop in getComputedStyle(el)` falls
        // through to `Reflect.has` on the empty `{}` target and is always
        // `false` — for every property, not just the one a caller happens to
        // probe. WPT's `assert_not_inherited()` starts with exactly that
        // check, so this alone made `float`/`clear` (and anything else) read
        // as "unsupported". Mirrors `get`'s non-empty-string heuristic, same
        // one `StylePropertyMapReadOnly.prototype.has` already uses.
        has: function(target, prop) {
            if (prop === 'getPropertyValue' || prop === 'length' || prop === 'item' || prop === 'cssText' || prop === Symbol.iterator) {
                return true;
            }
            if (typeof prop === 'string' && !/^\d+$/.test(prop)) {
                if (nid != null) return readProp(_lumen_style_kebab(prop)) !== '';
            }
            return false;
        }
    };
    // Return a Proxy if available (modern JS), otherwise a plain object with getPropertyValue.
    if (typeof Proxy !== 'undefined') {
        return new Proxy({}, handler);
    }
    // Fallback for environments without Proxy.
    return {
        getPropertyValue: function(name) {
            return readProp(String(name));
        }
    };
};

// Restore persisted databases for this origin (no-op on first visit / when no
// backend is installed). A new JS runtime is built on every page load, so this
// is what makes IndexedDB survive a reload.
if (typeof _lumen_idb_load === 'function') {
    try {
        var _idb_saved = _lumen_idb_load();
        if (_idb_saved) {
            var _idb_restored = _idb_deserialize(_idb_saved);
            if (_idb_restored && typeof _idb_restored === 'object') _idb_databases = _idb_restored;
        }
    } catch (e) { _lumen_console_error('IDB load: ' + e); }
}

// ── structuredClone (HTML LS §2.7 — StructuredSerialize/Deserialize) ─────────
// Handles: primitives (incl. BigInt), plain objects, arrays, Date, RegExp,
// Map, Set, Boolean/Number/String wrapper objects, ArrayBuffer, typed arrays
// (Int8..Float64, BigInt64/BigUint64), DataView, Error (incl. the six native
// subclasses and `cause`), Blob/File, ImageData. Preserves shared references
// and cycles via a memory map (same original → same clone). Throws a
// DataCloneError DOMException for non-serializable values (functions, symbols).
// `structuredClone(value, {transfer: [...]})` (HTML LS §2.7.3
// StructuredSerializeWithTransfer) detaches ArrayBuffer/OffscreenCanvas/
// ImageBitmap instead of copying them — see `_lumen_transfer_one` below.
// Not handled: MessagePort transfer, and other platform objects beyond the
// ones listed above.
// Extension point for `[Serializable]` platform interfaces (HTML LS §2.7.2).
// A platform object is not a plain object: cloned as one it loses its class and
// its internal slots, which for a File System Access handle means the clone is
// an inert `{}` instead of a handle (BUG-374 point 9). Interfaces that declare
// `[Serializable]` register a (test, clone) pair from their own shim; the list
// itself stays closed over, so a page can add a cloner for its own objects but
// cannot read or drop anyone else's.
(function() {
    var CLONERS = [];
    Object.defineProperty(__lumen_C, '__lumen_platform_cloners', {
        value: Object.freeze({
            register: function(test, clone) { CLONERS.push([test, clone]); },
            find: function(v) {
                for (var i = 0; i < CLONERS.length; i++) {
                    try { if (CLONERS[i][0](v)) return CLONERS[i][1]; } catch (e) {}
                }
                return null;
            }
        }),
        enumerable: false, writable: false, configurable: false
    });
})();

// Transfer steps (HTML LS §2.7.3) for one entry of a `structuredClone`
// `transfer` list: hands the underlying resource to a fresh object and
// neuters `orig` so further use observes a detached/closed source, matching
// the transfer semantics `postMessage` implementations rely on elsewhere in
// the platform. ArrayBuffer uses the engine's own detach (`.transfer()`,
// ECMA-262 ArrayBuffer.prototype.transfer, present since this V8 embed).
// OffscreenCanvas/ImageBitmap have no native detach here — both are thin JS
// wrappers around an integer `__canvas_id__` handle (`offscreen_canvas.rs`),
// so the handle is moved to a new wrapper and the original's copy is cleared;
// no native call is needed or exists for this. ImageBitmap is a real class
// (BUG-933) whose `__canvas_id__` is a prototype getter over a private slot,
// so its move is delegated to `_lumen_image_bitmap_transfer`, which the
// OffscreenCanvas module installs next to the class.
function _lumen_transfer_one(orig) {
    if (orig instanceof ArrayBuffer) {
        if (typeof orig.transfer !== 'function') {
            throw new DOMException(
                'structuredClone: ArrayBuffer transfer is not supported', 'DataCloneError');
        }
        try {
            return orig.transfer();
        } catch (e) {
            throw new DOMException(
                'structuredClone: the ArrayBuffer could not be transferred', 'DataCloneError');
        }
    }
    if (typeof OffscreenCanvas !== 'undefined' && orig instanceof OffscreenCanvas) {
        if (typeof orig.__canvas_id__ !== 'number') {
            throw new DOMException(
                'structuredClone: the OffscreenCanvas has already been transferred', 'DataCloneError');
        }
        var movedCanvas = Object.create(OffscreenCanvas.prototype);
        movedCanvas.__canvas_id__ = orig.__canvas_id__;
        movedCanvas.width = orig.width;
        movedCanvas.height = orig.height;
        movedCanvas._2d_context = null;
        orig.__canvas_id__ = undefined;
        orig.width = 0;
        orig.height = 0;
        orig._2d_context = null;
        return movedCanvas;
    }
    if (typeof _lumen_image_bitmap_transfer === 'function') {
        var movedBitmap = _lumen_image_bitmap_transfer(orig);
        if (movedBitmap !== null) return movedBitmap;
    }
    throw new DOMException(
        'structuredClone: value in transfer list is not transferable', 'DataCloneError');
}

function structuredClone(val, options) {
    var transferList = [];
    if (options && options.transfer !== undefined && options.transfer !== null) {
        if (typeof options.transfer.length !== 'number') {
            throw new TypeError('structuredClone: transfer is not a sequence');
        }
        transferList = Array.prototype.slice.call(options.transfer);
    }
    // memory: original object → its clone, so shared refs and cycles round-trip.
    // Transferables are resolved into this map up front (before the value is
    // walked at all), so `clone()`'s existing `memory.has(v)` check below
    // picks up the moved-to object automatically wherever the original is
    // encountered inside the graph.
    var memory = new Map();
    for (var ti = 0; ti < transferList.length; ti++) {
        var transferOrig = transferList[ti];
        if (memory.has(transferOrig)) {
            throw new DOMException(
                'structuredClone: duplicate object in transfer list', 'DataCloneError');
        }
        memory.set(transferOrig, _lumen_transfer_one(transferOrig));
    }
    function clone(v) {
        if (v === null) return null;
        var t = typeof v;
        if (t === 'undefined' || t === 'boolean' || t === 'number' ||
            t === 'string' || t === 'bigint') {
            return v;
        }
        if (t === 'symbol' || t === 'function') {
            throw new DOMException(
                'structuredClone: value could not be cloned', 'DataCloneError');
        }
        // t === 'object' from here on.
        if (memory.has(v)) return memory.get(v);
        // Value-immutable objects: no interior references → no cycle to register.
        if (v instanceof Date) return new Date(v.getTime());
        if (v instanceof RegExp) return new RegExp(v.source, v.flags);
        if (v instanceof Boolean) return new Boolean(v.valueOf());
        if (v instanceof Number) return new Number(v.valueOf());
        if (v instanceof String) return new String(v.valueOf());
        // Error (HTML LS §2.7.2): clones as the closest matching native error
        // type, carrying only `message`/`cause`/`stack` — never a subclass's
        // own custom properties (`error.foo = ...` must not survive).
        if (v instanceof Error) {
            var ERROR_CTORS = [EvalError, RangeError, ReferenceError,
                SyntaxError, TypeError, URIError, Error];
            var ErrCtor = Error;
            for (var ec = 0; ec < ERROR_CTORS.length; ec++) {
                if (v instanceof ERROR_CTORS[ec]) { ErrCtor = ERROR_CTORS[ec]; break; }
            }
            var hasMessage = Object.prototype.hasOwnProperty.call(v, 'message');
            var errClone = hasMessage ? new ErrCtor(v.message) : new ErrCtor();
            memory.set(v, errClone);
            if (Object.prototype.hasOwnProperty.call(v, 'cause')) {
                errClone.cause = clone(v.cause);
            }
            if (typeof v.stack === 'string') errClone.stack = v.stack;
            return errClone;
        }
        // Blob (File API §4): copy the byte buffer. `File` (§7) is not handled
        // here -- `file_input.rs`'s shim overrides the global `File` after this
        // script runs with a token-backed implementation (a real file-input
        // selection carries no in-memory bytes at all) and registers its own
        // `__lumen_platform_cloners` entry, the same extension point
        // `filesystem_access.rs`'s handles use, checked further below.
        if (typeof Blob !== 'undefined' && v instanceof Blob &&
            !(typeof globalThis.File !== 'undefined' && v instanceof globalThis.File)) {
            var blobClone = Object.create(Blob.prototype);
            blobClone._bytes = v._bytes.slice(0);
            blobClone._type = v._type;
            memory.set(v, blobClone);
            return blobClone;
        }
        // ImageData (HTML LS §2.7.2, Canvas §4.15): copy the pixel buffer into
        // a fresh internal slot, mirroring the constructor's own storage.
        if (typeof ImageData !== 'undefined' && v instanceof ImageData) {
            var srcSlot = v.__image_data__;
            var imgClone = Object.create(ImageData.prototype);
            _lumen_slot(imgClone, '__image_data__', {
                width: srcSlot.width, height: srcSlot.height,
                data: srcSlot.data.slice(0),
                colorSpace: srcSlot.colorSpace, pixelFormat: srcSlot.pixelFormat,
            });
            memory.set(v, imgClone);
            return imgClone;
        }
        // Binary data: copy the backing buffer, then re-view it.
        if (v instanceof ArrayBuffer) {
            var abClone = v.slice(0);
            memory.set(v, abClone);
            return abClone;
        }
        if (typeof SharedArrayBuffer !== 'undefined' && v instanceof SharedArrayBuffer) {
            // A SharedArrayBuffer is shared by reference, never copied.
            memory.set(v, v);
            return v;
        }
        if (ArrayBuffer.isView(v)) {
            var srcBuf = v.buffer;
            var bufClone = memory.get(srcBuf);
            if (bufClone === undefined) {
                bufClone = srcBuf.slice(0);
                memory.set(srcBuf, bufClone);
            }
            var viewClone = (v instanceof DataView)
                ? new DataView(bufClone, v.byteOffset, v.byteLength)
                : new v.constructor(bufClone, v.byteOffset, v.length);
            memory.set(v, viewClone);
            return viewClone;
        }
        if (v instanceof Map) {
            var m = new Map();
            memory.set(v, m);
            v.forEach(function(entryVal, entryKey) {
                m.set(clone(entryKey), clone(entryVal));
            });
            return m;
        }
        if (v instanceof Set) {
            var s = new Set();
            memory.set(v, s);
            v.forEach(function(entryVal) { s.add(clone(entryVal)); });
            return s;
        }
        if (Array.isArray(v)) {
            var arr = new Array(v.length);
            memory.set(v, arr);
            for (var i = 0; i < v.length; i++) arr[i] = clone(v[i]);
            return arr;
        }
        // A `[Serializable]` platform object serializes through its own shim.
        var platformClone = __lumen_C.__lumen_platform_cloners.find(v);
        if (platformClone) {
            var pc = platformClone(v);
            memory.set(v, pc);
            return pc;
        }
        // Plain object: own enumerable string-keyed properties only (symbol keys
        // are dropped, matching the spec's serialization of ordinary objects).
        var out = {};
        memory.set(v, out);
        var keys = Object.keys(v);
        for (var k = 0; k < keys.length; k++) out[keys[k]] = clone(v[keys[k]]);
        return out;
    }
    return clone(val);
}
window.structuredClone = structuredClone;

// ── Page lifecycle driver functions (called from Rust via QuickJsRuntime) ─────

// Whether the 'interactive' pass already ran its DOMContentLoaded half.
// `_lumen_deferred_scripts_begin` flips readyState and fires readystatechange
// before the parser's deferred list runs; `_lumen_apply_ready_state` then
// re-enters once for the DOMContentLoaded half.
var _lumen_dcl_done = false;

// HTML LS «the end»: readyState becomes 'interactive' and readystatechange
// fires BEFORE the deferred script list executes; DOMContentLoaded waits for
// `_lumen_apply_ready_state('interactive')` after that list drains.
function _lumen_deferred_scripts_begin() {
    if (_doc_ready_state !== 'loading' || _lumen_dcl_done) return;
    _doc_ready_state = 'interactive';
    document.dispatchEvent(new Event('readystatechange', { bubbles: false, cancelable: false }));
}

// Drive document.readyState forward: 'loading' → 'interactive' → 'complete'.
// Idempotent — state only advances forward.
// Called by Rust: after HTML parse → 'interactive'; after all resources loaded → 'complete'.
function _lumen_apply_ready_state(state) {
    if (state === 'interactive' && _lumen_dcl_done) return;
    if (state === 'interactive' && _doc_ready_state !== 'loading' && _doc_ready_state !== 'interactive') return;
    if (state === 'complete' && _doc_ready_state === 'complete') return;
    // A 'complete' that arrives while the interactive pass is still owed (the
    // deferred-begin path above, or a close() racing it) must not skip
    // DOMContentLoaded — run the interactive half first.
    if (state === 'complete' && !_lumen_dcl_done && _doc_ready_state !== 'complete') {
        _lumen_apply_ready_state('interactive');
    }
    // BUG-1129: inserted external scripts still loading delay `complete`;
    // `_lumen_load_delay_done` comes back here once the last one finishes.
    if (state === 'complete' && typeof _lumen_load_delay_count === 'number' && _lumen_load_delay_count > 0) {
        _lumen_load_deferred = true;
        return;
    }
    // Only the deferred-begin re-entry skips readystatechange — 'complete'
    // still owes its own event for the interactive→complete transition.
    var rsAlreadyFired = (state === 'interactive' && _doc_ready_state === 'interactive');
    _doc_ready_state = state;
    // readystatechange on document
    if (!rsAlreadyFired) {
        var rsEv = new Event('readystatechange', { bubbles: false, cancelable: false });
        document.dispatchEvent(rsEv);
    }
    if (state === 'interactive') {
        _lumen_dcl_done = true;
        // BUG-568: «the end» step 3 — the `defer` scripts `document.write()`
        // produced run after readyState turns 'interactive' and before
        // DOMContentLoaded, like the markup's own deferred list.
        if (typeof _lumen_dw_run_deferred === 'function') _lumen_dw_run_deferred();
        // BUG-826: the parser's `<link rel=preload|modulepreload|prefetch>`
        // elements start their fetch here — parsing is done, so the document
        // holds every hint the markup carries, and a hint appended by a head
        // script has already run through the insertion hook (the per-node
        // guard keeps it from running twice).
        _lumen_link_hints_scan();
        // BUG-838: the parser's `<script src="">` elements report their `error`
        // from here for the same reason — the markup's scripts never pass
        // through the insertion hook, and the shell's collector drops an empty
        // src without a word. The per-node guard keeps an element a head script
        // already appended from reporting twice.
        _lumen_script_empty_src_scan();
        // BUG-804: the parser's `<style>` blocks report `load` (or `error`, if
        // an `@import` inside cannot be obtained) from here — same reason
        // again, and the per-node flag keeps a `<style>` a head script built
        // from reporting its first update twice.
        _lumen_style_blocks_scan();
        // BUG-798: the parser's `<embed src>`/`<object data>` elements start
        // their fetch from here — same reason again, neither ever passes
        // through the insertion hook. The per-node URL record keeps an
        // element a head script already appended from reporting twice.
        _lumen_embed_object_scan();
        // BUG-804: the parser's `<track>` elements start the §4.8.11.1 track
        // processing model from here — same reason once more. The model itself
        // lives in the media shim (`video_bindings.rs`), which is its own
        // `rt.eval` and is absent from the DOM-less runtimes, hence the guard.
        if (typeof _lumen_track_elements_scan === 'function') _lumen_track_elements_scan();
        // BUG-851: a `<details open>` the parser wrote owes a `toggle` event for
        // the same reason — markup never passes through the attribute-write hook
        // that the §4.11.1 change steps hang on. The per-node record keeps an
        // element a script has already moved from reporting a second time.
        _lumen_details_open_scan();
        // DOMContentLoaded fires on document (bubbles) then window
        var dcl = new Event('DOMContentLoaded', { bubbles: true, cancelable: false });
        document.dispatchEvent(dcl);
        var winArr = _domcontentloaded_win_listeners.slice();
        for (var i = 0; i < winArr.length; i++) {
            try { winArr[i].call(window, dcl); } catch(e) { _lumen_report_exception(e); }
        }
        // HTML LS §6.6.6 «flush autofocus candidates» (BUG-381): once parsing is
        // done, focus the first `[autofocus]` element in the document — unless a
        // DOMContentLoaded handler already moved focus itself — or the user is
        // typing in the address bar (UX-FOCUS-ARBITER).
        if (_lumen_last_focused_nid === -1 &&
            !_lumen_chrome_has_keyboard()) {
            var afNid = _lumen_find_autofocus_in(_lumen_root_nid);
            if (afNid !== -1 && _lumen_is_focusable(afNid)) {
                var afEl = _lumen_make_element(afNid);
                if (afEl && typeof afEl.focus === 'function') { try { afEl.focus(); } catch(e) {} }
            }
        }
    } else if (state === 'complete') {
        // HTML LS §8.1.7.2.1: `<body onload="…">` is the window's `load` handler. The
        // content attribute is compiled when the element's wrapper is first built
        // (`_lumen_make_element`), and a page that never touches `document.body`
        // never builds it — touch it here so the handler reaches `window.onload`.
        try { void document.body; } catch(e) {}
        // load fires on window (does not bubble)
        var loadEv = new Event('load', { bubbles: false, cancelable: false });
        var loadArr = _load_listeners.slice();
        for (var j = 0; j < loadArr.length; j++) {
            try { loadArr[j].call(window, loadEv); } catch(e) { _lumen_report_exception(e); }
        }
        if (typeof window.onload === 'function') {
            try { window.onload.call(window, loadEv); } catch(e) { _lumen_report_exception(e); }
        }
    }
}

// Drive document.visibilityState.  Called from Rust on window focus/blur.
// hidden=true → 'hidden'; hidden=false → 'visible'.
// Fires visibilitychange on document + window listeners if state changed.
function _lumen_apply_visibility(hidden) {
    if (_doc_hidden === hidden) return;
    _doc_hidden = hidden;
    _doc_visibility_state = hidden ? 'hidden' : 'visible';
    var ev = new Event('visibilitychange', { bubbles: true, cancelable: false });
    document.dispatchEvent(ev);
    var vcArr = _visibilitychange_listeners.slice();
    for (var i = 0; i < vcArr.length; i++) {
        try { vcArr[i].call(window, ev); } catch(e) { _lumen_report_exception(e); }
    }
}

// BUG-998: a page thawed from a bfcache Frozen entry (`bfcache_thaw`, see
// crates/shell/src/lumen/bfcache.rs) gets a brand-new runtime via
// `install_dom` — `_doc_ready_state` above initialises to 'loading' just as
// it would for a real navigation. But a thaw is not a real navigation: HTML
// LS §8.6 "reactivate a document" restores an already-complete document and
// fires only `pageshow(persisted=true)` — `readystatechange`/
// `DOMContentLoaded`/`load` must NOT refire. Calling
// `_lumen_apply_ready_state('complete')` would do exactly that (it dispatches
// `readystatechange` and the `load` listeners), so a thawed page needs the
// state set directly, with no event dispatch. Without this, `readyState`
// stays stuck at 'loading' forever — a thawed page never reports itself
// ready.
function _lumen_mark_ready_state_restored() {
    _doc_ready_state = 'complete';
}
__lumen_C._lumen_apply_ready_state = _lumen_apply_ready_state;
__lumen_C._lumen_deferred_scripts_begin = _lumen_deferred_scripts_begin;
__lumen_C._lumen_apply_visibility  = _lumen_apply_visibility;
__lumen_C._lumen_mark_ready_state_restored = _lumen_mark_ready_state_restored;

// ── <dialog> modal stack (HTML5 §4.11.7) ─────────────────────────────────────
// Tracks nids of dialogs opened via showModal(), in open order.
// Maintained by _lumen_make_element's showModal/close methods (see below).
var _lumen_modal_dialog_nids = [];

// nid of the element that had keyboard focus immediately before the most
// recent showModal() call (-1 = none). Used to restore focus on close.
var _lumen_last_focused_nid = -1;

// Per-dialog saved focus nid: restored when that dialog closes.
var _lumen_dialog_prev_focus = {};

// DFS search for the first descendant of `container_nid` that has an
// `autofocus` attribute. Returns its nid, or -1 if none found.
// Presence is tested through `_lumen_has_attr`, not `!== undefined`: on the V8
// bindings a missing attribute reads as `null` (BUG-442), which made this
// return the container's first child on every call.
function _lumen_find_autofocus_in(container_nid) {
    var queue = _lumen_get_children(container_nid).slice();
    while (queue.length > 0) {
        var cur = queue.shift();
        if (_lumen_has_attr(cur, 'autofocus')) return cur;
        var ch = _lumen_get_children(cur);
        for (var i = 0; i < ch.length; i++) queue.push(ch[i]);
    }
    return -1;
}

// Shared "close the dialog" steps (HTML LS §4.11.7 close()/requestClose()):
// set returnValue if given, remove open/modal state, pop the modal stack,
// restore the previously-focused element, fire `close`. Called by both
// `dialog.close()` and (after a non-prevented `cancel` event) `requestClose()`.
function _lumen_dialog_close_steps(wrapper, nid, rv) {
    if (rv !== undefined) { _lumen_wrapper_set_slot(wrapper, '__returnValue__', String(rv)); }
    _lumen_remove_attr(nid, 'open');
    _lumen_remove_attr(nid, 'data-lumen-modal');
    var idx = _lumen_modal_dialog_nids.indexOf(nid);
    if (idx >= 0) _lumen_modal_dialog_nids.splice(idx, 1);
    // HTML LS §6.6.3: restore focus to the element that was focused before open.
    var prev = _lumen_dialog_prev_focus[nid];
    delete _lumen_dialog_prev_focus[nid];
    if (prev !== undefined && prev !== -1) {
        _lumen_request_focus(prev);
    } else {
        _lumen_request_blur();
    }
    var closeEvt = new Event('close', { bubbles: false, cancelable: false });
    _lumen_dispatch(nid, closeEvt);
}

// ── Focus management (HTML LS §6.6) ──────────────────────────────────────────
// BUG-381. The shell owns the real focus state (`Shell.focused_node` — it feeds
// `:focus` matching, keyboard/IME routing and the platform a11y bridge) and
// reports every change here through `_lumen_focus_update`. The page moves focus
// the other way: `element.focus()` updates this side synchronously (the spec
// requires `document.activeElement` to be current on the very next statement)
// and queues `_lumen_request_focus` for the shell to apply on its next pump.
// Both directions funnel through `_lumen_focus_update`, so the event sequence is
// emitted exactly once and `_lumen_last_focused_nid` keeps a single writer.

// Tags whose `disabled` content attribute takes them out of the focus order.
var _LUMEN_DISABLEABLE_TAGS = {
    INPUT: 1, SELECT: 1, TEXTAREA: 1, BUTTON: 1, OPTGROUP: 1, OPTION: 1, FIELDSET: 1,
};

// Tags that are focusable without a `tabindex` attribute (HTML LS §6.6.1).
// `A`/`AREA` (need `href`), `INPUT` (any type but `hidden`) and `AUDIO`/`VIDEO`
// (need `controls`) are conditional, so they are handled separately below.
var _LUMEN_FOCUSABLE_TAGS = {
    SELECT: 1, TEXTAREA: 1, BUTTON: 1, IFRAME: 1, EMBED: 1, OBJECT: 1, SUMMARY: 1,
};

// Tags whose `tabIndex` IDL getter defaults to 0 with no `tabindex` attribute
// present (HTML LS §6.6.6 "tabIndex" getter steps) — a fixed per-tag table,
// unconditional on any other attribute (`<button disabled>`/`<input
// type=hidden>` still default to 0; `<embed>` is NOT in this table despite
// being in `_LUMEN_FOCUSABLE_TAGS` above, and defaults to −1). `SUMMARY` is
// handled separately below: it defaults to 0 only when it is *the* summary
// for its parent `<details>` (`_lumen_summary_details_parent`).
var _LUMEN_TABINDEX_DEFAULT_ZERO_TAGS = {
    A: 1, AREA: 1, BUTTON: 1, FRAME: 1, IFRAME: 1, INPUT: 1, OBJECT: 1, SELECT: 1, TEXTAREA: 1,
};

// HTML LS §2.4.4.1 «rules for parsing integers»: skip ASCII whitespace, take an
// optional sign, require at least one ASCII digit, then «collect a sequence of
// code points that are ASCII digits» and STOP. Returns null on error (absent,
// empty, no digit where one is required).
//
// BUG-452: the trailing tail is ignored, not rejected. This used to bail out on
// the first non-digit («deliberately stricter than parseInt, which would accept
// '12px'»), which is stricter than the spec rather than than `parseInt`: step 8
// collects digits and returns, so `'100em'`, `'100.999'`, `'100#!?'` and
// `'0x100'` are 100/100/100/**0**, not errors. Three WPT expectations turn on
// exactly that (`2d.canvas.host.size.attributes.parse.{hex,trailingjunk,em}`),
// and `tabindex='3zzz'` answered −1 instead of 3 through the same line.
// `trim()` is likewise not the spec's skip: it also eats U+00A0 and the rest of
// Unicode whitespace, where §2.4.4.1 skips ASCII whitespace only.
function _lumen_parse_integer(v) {
    if (v === null || v === undefined) return null;
    var s = String(v);
    var i = 0;
    // ASCII whitespace: TAB, LF, FF, CR, SPACE (Infra §4.6).
    while (i < s.length) {
        var ws = s.charCodeAt(i);
        if (ws !== 9 && ws !== 10 && ws !== 12 && ws !== 13 && ws !== 32) break;
        i++;
    }
    if (i >= s.length) return null;
    var sign = 1;
    if (s.charAt(i) === '-') { sign = -1; i++; }
    else if (s.charAt(i) === '+') { i++; }
    if (i >= s.length) return null;
    var c = s.charCodeAt(i);
    if (c < 48 || c > 57) return null;
    var n = 0;
    for (; i < s.length; i++) {
        c = s.charCodeAt(i);
        if (c < 48 || c > 57) break;
        n = n * 10 + (c - 48);
    }
    return sign * n;
}

// Reflection range guards (HTML LS §2.6.2). A reflected `long` answers the
// default outside −2147483648…2147483647, a reflected `unsigned long` outside
// 0…2147483647 — the parse itself has no upper bound, so without these
// `<img width="2147483648">` read back verbatim as 2147483648.
var _LUMEN_LONG_MAX = 2147483647;
var _LUMEN_LONG_MIN = -2147483648;

// Nearest inclusive ancestor of `nid` that is an element, or -1. The shell
// tracks focus by layout box and a box's node can be a text node, while the
// spec-level focus surface only ever exposes elements.
function _lumen_nearest_element_nid(nid) {
    var cur = nid;
    for (var guard = 0; guard < 512; guard++) {
        if (cur === null || cur === undefined || cur === -1) return -1;
        if (!_lumen_is_text_node(cur) && !_lumen_is_comment_node(cur)) return cur;
        cur = _lumen_u2n(_lumen_get_parent(cur));
    }
    return -1;
}

// HTML LS §6.6.1 — can `nid` become a focusable area? `<body>`/`<html>` answer
// yes because scripts legitimately focus them to drop focus back to the
// viewport, even though they carry no tab index of their own.
function _lumen_is_focusable(nid) {
    if (nid === null || nid === undefined || nid === -1) return false;
    if (_lumen_is_text_node(nid) || _lumen_is_comment_node(nid)) return false;
    // HTML LS §6.7: nothing inside an inert subtree is focusable. Same walk
    // also catches the `hidden` attribute (BUG-600) — it takes an element and
    // its whole subtree out of rendering, so no descendant is focusable either.
    // Walks the *flat tree* (BUG-619): a light-DOM parent pointer stops dead
    // at a ShadowRoot, so once it's exhausted, cross to the root's host and
    // keep walking — inertness on a shadow host must reach non-slotted
    // shadow-tree children too, not just slotted ones (which keep their
    // light-DOM parent pointer to the host already).
    var anc = nid;
    for (var guard = 0; guard < 512 && anc !== null && anc !== undefined; guard++) {
        if (_lumen_has_attr(anc, 'inert') || _lumen_has_attr(anc, 'hidden')) return false;
        var next = _lumen_u2n(_lumen_get_parent(anc));
        if (next === null) next = _lumen_u2n(_lumen_get_shadow_root_host(anc));
        anc = next;
    }
    var tag = (_lumen_get_tag_name(nid) || '').toUpperCase();
    if (_LUMEN_DISABLEABLE_TAGS[tag] === 1 && _lumen_has_attr(nid, 'disabled')) {
        return false;
    }
    // BUG-600: a form control disabled via an ancestor `<fieldset disabled>`
    // (not itself carrying `disabled`) is equally unfocusable, except inside
    // that fieldset's first `<legend>` child (HTML5 §4.10.16). Reuses the
    // `:disabled` selector matcher (`forms.rs::is_actually_disabled`) rather
    // than re-walking the fieldset/legend exemption in JS.
    if (_LUMEN_DISABLEABLE_TAGS[tag] === 1 && _lumen_node_matches_selector(nid, ':disabled')) {
        return false;
    }
    // An explicit, parseable `tabindex` makes any element focusable.
    if (_lumen_parse_integer(_lumen_u2n(_lumen_get_attr(nid, 'tabindex'))) !== null) return true;
    var ce = _lumen_u2n(_lumen_get_attr(nid, 'contenteditable'));
    if (ce !== null && String(ce).toLowerCase() !== 'false') return true;
    if (tag === 'INPUT') {
        return (_lumen_u2n(_lumen_get_attr(nid, 'type')) || '').toLowerCase() !== 'hidden';
    }
    if (tag === 'A' || tag === 'AREA') return _lumen_has_attr(nid, 'href');
    if (tag === 'AUDIO' || tag === 'VIDEO') return _lumen_has_attr(nid, 'controls');
    if (tag === 'BODY' || tag === 'HTML') return true;
    // HTML LS §6.6.3 "the focusing steps": a <label> with no `tabindex` of
    // its own (the explicit-tabindex case already returned above) is a
    // focusable area exactly when its associated control is (BUG-951) — the
    // label itself never receives focus in that case, `focus()` forwards.
    if (tag === 'LABEL') {
        var ctrl = _lumen_label_control_nid(nid);
        return ctrl !== -1 && _lumen_is_focusable(ctrl);
    }
    // HTML LS §6.6.1: a shadow host whose shadow root has `delegatesFocus`
    // is itself a focusable area — `focus()` then redirects into the shadow
    // tree (see `_lumen_shadow_delegates_focus`).
    if (_lumen_shadow_delegates_focus(nid)) return true;
    return _LUMEN_FOCUSABLE_TAGS[tag] === 1;
}

// `true` when `nid` hosts a shadow root created with `delegatesFocus: true`
// (the flag `attachShadow()` recorded in `_lumen_shadow_root_init`).
function _lumen_shadow_delegates_focus(nid) {
    var sr = _lumen_u2n(_lumen_get_shadow_root(nid));
    if (sr === null || sr === undefined) return false;
    var init = _lumen_shadow_root_init[sr];
    return !!(init && init.delegatesFocus);
}

// First focusable area in `nid`'s subtree, in tree order. A nested
// delegatesFocus host delegates into its own shadow tree first; slotted
// light-DOM children are reached through the ordinary child pointers.
function _lumen_first_focusable_in(nid) {
    var children = _lumen_get_children(nid);
    for (var i = 0; i < children.length; i++) {
        var cur = children[i];
        if (_lumen_is_text_node(cur) || _lumen_is_comment_node(cur)) continue;
        if (_lumen_shadow_delegates_focus(cur)) {
            var inner = _lumen_first_focusable_in(_lumen_u2n(_lumen_get_shadow_root(cur)));
            if (inner !== -1) return inner;
        }
        if (_lumen_is_focusable(cur)) return cur;
        var deep = _lumen_first_focusable_in(cur);
        if (deep !== -1) return deep;
    }
    return -1;
}

// Dispatch one focus-family event. `focus`/`blur` do not bubble and must not
// reach document-level listeners either, which is why this cannot reuse
// `_lumen_dispatch_rich` (that one runs the document listeners even for a
// non-bubbling event). `on<type>` properties are honoured at every hop, so
// `el.onfocus = fn` works next to `addEventListener('focus', fn)`.
function _lumen_dispatch_focus_event(nid, type, bubbles, related) {
    var ev = new FocusEvent(type, {
        bubbles: bubbles, cancelable: false, composed: true, isTrusted: true, relatedTarget: related,
    });
    ev.target = _lumen_make_element(nid);
    var cur = nid;
    for (var guard = 0; guard < 512 && cur !== null && cur !== undefined; guard++) {
        var el = _lumen_make_element(cur);
        ev.currentTarget = el;
        var arr = _lumen_listeners[String(cur) + ':' + type];
        if (arr) {
            var copy = arr.slice();
            for (var i = 0; i < copy.length; i++) {
                if (ev.cancelBubble) break;
                try { copy[i].call(el, ev); } catch (e) { _lumen_report_exception(e); }
                if (ev._stopImmediate) break;
            }
        }
        if (el && typeof el['on' + type] === 'function') {
            try { el['on' + type].call(el, ev); } catch (e) { _lumen_report_exception(e); }
        }
        if (!bubbles || ev.cancelBubble || ev._stopImmediate) break;
        cur = _lumen_u2n(_lumen_get_parent(cur));
    }
    if (bubbles && !ev.cancelBubble && !ev._stopImmediate) {
        var darr = _lumen_listeners[String(_LUMEN_DOC_LISTENER_NID) + ':' + type];
        if (darr) {
            var dcopy = darr.slice();
            ev.currentTarget = document;
            for (var j = 0; j < dcopy.length; j++) {
                if (ev.cancelBubble) break;
                try { dcopy[j].call(document, ev); } catch (e) { _lumen_report_exception(e); }
                if (ev._stopImmediate) break;
            }
        }
    }
    ev.currentTarget = null;
}

// HTML LS §6.6.4/§6.6.5 — record a focus change and fire the event sequence
// `blur` (old) → `focusout` (old) → `focus` (new) → `focusin` (new).
// `newNid` is a node id, or -1/null for «nothing focused». Idempotent: focusing
// the already-focused node fires nothing, which is exactly what stops the
// shell's echo of a page-initiated `focus()` from dispatching a second round.
function _lumen_focus_update(newNid) {
    if (newNid === null || newNid === undefined) newNid = -1;
    newNid = (newNid === -1) ? -1 : _lumen_nearest_element_nid(newNid);
    var oldNid = _lumen_last_focused_nid;
    if (oldNid === null || oldNid === undefined) oldNid = -1;
    if (oldNid === newNid) return;
    _lumen_last_focused_nid = newNid;
    // A focus move ends keyboard-held `:active` — the pressed Space/Enter
    // lost its activation target (WPT checkable-active-onblur*). Also
    // disarms the keyup clear so it cannot wipe a later pointer `:active`.
    _lumen_kb_active_held = false;
    if (typeof _lumen_set_active_mirror === 'function') {
        _lumen_set_active_mirror(-1, false);
    }
    var oldEl = (oldNid !== -1) ? _lumen_make_element(oldNid) : null;
    var newEl = (newNid !== -1) ? _lumen_make_element(newNid) : null;
    if (oldEl !== null) {
        // HTML LS §4.10.5.3: a text-like control that received `input` since
        // it was focused commits with `change` as part of losing focus —
        // dispatched ahead of `blur`, matching the unfocusing steps.
        if (_lumen_text_change_pending[oldNid] === true) {
            delete _lumen_text_change_pending[oldNid];
            _lumen_dispatch_rich(oldNid, new Event('change', { bubbles: true, cancelable: false, composed: false }));
        }
        _lumen_dispatch_focus_event(oldNid, 'blur', false, newEl);
        _lumen_dispatch_focus_event(oldNid, 'focusout', true, newEl);
    }
    if (newEl !== null) {
        _lumen_dispatch_focus_event(newNid, 'focus', false, oldEl);
        _lumen_dispatch_focus_event(newNid, 'focusin', true, oldEl);
    }
    // Interest Invokers: focus entering/leaving an invoker or its target
    // (re)arms the interest delays.
    _lumen_interest_note_focus();
}
__lumen_C._lumen_focus_update = _lumen_focus_update;

// HTML LS §6.6.2 "focus fixup rule" (BUG-600): whenever the element holding
// focus stops being a focusable area (gets `disabled`, `hidden`, loses its
// `tabindex`, has `contentEditable` turned off, or its enclosing `<fieldset>`
// becomes disabled), the UA must move focus away at the next "update the
// rendering" step. No dialog/popover-aware target selection here (none of
// this bug's subtests nest a `<dialog>`), so the fallback is always
// `document.body` — exactly what `_lumen_focus_update(-1)` already produces
// via `activeElement`'s no-focus branch. Called from `_lumen_run_raf_callbacks`
// (`web_api_shim_mid_b.js`), the shim's stand-in for that per-frame step.
// CSS Overflow L5 §3.3: while a scroll-control pseudo-element (`::scroll-
// marker`/`::scroll-button()`) holds focus the shell reports the scroll
// container as `focused_node` — but the container is not a focusable area,
// so the fixup below would drop it (and `_lumen_request_blur` would then
// clear the shell's pseudo focus on the next pump). The flag mirrors
// `notify_pseudo_focus`; `activeElement` keeps reading the container nid.
var _lumen_pseudo_focus_on = false;
function _lumen_pseudo_focus_set(on) { _lumen_pseudo_focus_on = !!on; }
__lumen_C._lumen_pseudo_focus_set = _lumen_pseudo_focus_set;

function _lumen_focus_fixup() {
    if (_lumen_pseudo_focus_on) return;
    var nid = _lumen_last_focused_nid;
    if (nid === null || nid === undefined || nid === -1) return;
    if (!_lumen_is_focusable(nid) || _lumen_focus_not_rendered(nid)) _lumen_focus_drop();
}

// BUG-1451: the shell's focus (and the engine-side `:focus` mirror) must follow
// the shim's: a fixup that only reset `_lumen_last_focused_nid` left
// `matches(':focus')` true. `_lumen_request_blur` clears both.
function _lumen_focus_drop() {
    _lumen_request_blur();
    _lumen_focus_update(-1);
}

// HTML LS §6.6.2 "being rendered": the element or any flat-tree ancestor is
// `display: none` (no box, so the element stops being a focusable area).
function _lumen_focus_not_rendered(nid) {
    // No published layout at all (worker/test contexts, parser time): nothing
    // can be judged «not rendered».
    var bid = _lumen_u2n(_lumen_get_body());
    if (bid === null || _lumen_get_computed_style(bid, 'display') === '') return false;
    var htmlId = _lumen_u2n(_lumen_get_html_element());
    var anc = nid;
    for (var guard = 0; guard < 512 && anc !== null && anc !== undefined; guard++) {
        // A shadow root publishes no computed style (no box by design —
        // box_tree/build.rs BoxKind::Skip) — it is not a `display: none`
        // ancestor; hop straight to its host (BUG-1777 focus fixup drop).
        if (_lumen_is_shadow_root(anc)) {
            anc = _lumen_u2n(_lumen_get_shadow_root_host(anc));
            continue;
        }
        var d = _lumen_get_computed_style(anc, 'display');
        if (d === 'none' || d === '') return true;
        if (anc === htmlId) return false;
        var next = _lumen_u2n(_lumen_get_parent(anc));
        if (next === null) next = _lumen_u2n(_lumen_get_shadow_root_host(anc));
        anc = next;
    }
    return false;
}

// BUG-1451: the focused element left the document (`remove()`, `innerHTML = ''`
// on an ancestor) — HTML LS §6.6.2 hands focus back to the viewport, so
// `document.activeElement` becomes `<body>` straight away instead of at the
// next frame. Called lazily from every reader/writer of focus state.
function _lumen_focus_drop_if_disconnected() {
    var nid = _lumen_last_focused_nid;
    if (nid === null || nid === undefined || nid === -1) return;
    if (!_lumen_resource_is_connected(nid)) _lumen_focus_drop();
}
__lumen_C._lumen_focus_fixup = _lumen_focus_fixup;

// UX-FOCUS-ARBITER: `true` while the address bar owns the keyboard (the native
// is absent in contexts that never install it).
function _lumen_chrome_has_keyboard() {
    return typeof _lumen_chrome_owns_keyboard === 'function' && _lumen_chrome_owns_keyboard();
}

// HTML LS §6.6.3 — `HTMLElement.focus(options)` / `HTMLElement.blur()`. The
// shell is notified through the very `_lumen_request_focus`/`_lumen_request_blur`
// pair `<dialog>.showModal()` already used, so `:focus`, keyboard routing and
// the a11y bridge follow on its next pump.
HTMLElement.prototype.focus = function(options) {
    var nid = this.__nid__;
    if (nid === null || nid === undefined) return;
    // UX-FOCUS-ARBITER: while the user types in the address bar a script cannot
    // take the keyboard from it — the call is a silent no-op.
    if (_lumen_chrome_has_keyboard()) return;
    var target = this;
    // BUG-951: a <label> that is not a focusable area itself (no `tabindex`
    // of its own) forwards focus to its associated control. BUG-621: the
    // label's own focusability — including an `inert` label or an inert
    // ancestor — must not gate that forwarding; only the control's does
    // (`inert-label-focus.html`, matches Chromium's HTMLLabelElement::focus).
    if ((_lumen_get_tag_name(nid) || '').toUpperCase() === 'LABEL' &&
        !(_lumen_parse_integer(_lumen_u2n(_lumen_get_attr(nid, 'tabindex'))) !== null &&
          _lumen_is_focusable(nid))) {
        nid = _lumen_label_control_nid(nid);
        if (nid === -1) return;
        target = _lumen_make_element(nid);
    }
    // HTML LS §6.6.3 «delegate focus»: a shadow host whose shadow root has
    // `delegatesFocus` forwards focus to the first focusable area inside the
    // shadow tree; with none, the host itself keeps focus.
    if (_lumen_shadow_delegates_focus(nid)) {
        var delegated = _lumen_first_focusable_in(_lumen_u2n(_lumen_get_shadow_root(nid)));
        if (delegated !== -1) {
            nid = delegated;
            target = _lumen_make_element(delegated);
        }
    }
    if (!_lumen_is_focusable(nid) || !_lumen_resource_is_connected(nid)) return;
    _lumen_request_focus(nid);
    _lumen_focus_update(nid);
    // The `blur`/`focusout` listeners of the previous element may have removed
    // the new target from the document (BUG-1451, `focus-within-removal.html`).
    _lumen_focus_drop_if_disconnected();
    // HTML LS §6.6.3 «scroll into view» step, unless the caller opted out.
    // Фокус центрирует цель, только если она не видна целиком
    // («center if needed») — WPT `focus-centers-element` сверяет с
    // `scrollIntoView({block:'center', inline:'center'})`.
    if (!(options && options.preventScroll) && target && typeof target.scrollIntoView === 'function') {
        try { target.scrollIntoView(_LUMEN_SIV_CENTER_IF_NEEDED); } catch (e) {}
    }
};
HTMLElement.prototype.blur = function() {
    var nid = this.__nid__;
    if (nid === null || nid === undefined) return;
    // Blurring an element that is not focused is a no-op (HTML LS §6.6.3).
    if (_lumen_last_focused_nid !== _lumen_nearest_element_nid(nid)) return;
    _lumen_request_blur();
    _lumen_focus_update(-1);
};

// HTML LS §7.2.2 — `window.focus()` / `window.blur()`. Lumen never lets a page
// raise or lower its own OS window (that stays a user action), so both are
// no-ops; they exist because feature detection and focus-trap code call them
// unconditionally and used to die on `is not a function`.
window.focus = function() {};
window.blur  = function() {};

// BUG-623 — `window.find(string, caseSensitive, backwards, wrapAround, …)`:
// legacy, unspecified text search (Firefox/Safari/Chromium all ship it). Walks
// the *flat tree* (a shadow host's shadow root instead of its light children,
// a `<slot>`'s assigned nodes instead of its fallback), skipping what the user
// cannot find in page: inert subtrees (HTML LS §6.7), everything outside the
// topmost modal `<dialog>` (it makes the rest of the document inert), `hidden`,
// `display:none` and non-rendered containers. The search starts at the end of
// the current selection (or its start, backwards) and, on a match, selects it
// — so repeated calls step through occurrences, and without `wrapAround` the
// call after the last one answers `false`. Text is matched per concatenated
// run of text nodes, so a match may span inline element boundaries.
var _LUMEN_FIND_SKIP_TAGS = {
    HEAD: 1, SCRIPT: 1, STYLE: 1, TEMPLATE: 1, NOSCRIPT: 1, TITLE: 1,
    IFRAME: 1, OBJECT: 1, EMBED: 1, SELECT: 1, TEXTAREA: 1, INPUT: 1
};

function _lumen_find_slot_assigned(slot_nid) {
    var host_nid = _lumen_u2n(_lumen_get_shadow_root_host(slot_nid));
    if (host_nid === null) return null;
    var name = _lumen_u2n(_lumen_get_attr(slot_nid, 'name')) || '';
    var kids = _lumen_get_children(host_nid);
    var out = [];
    for (var i = 0; i < kids.length; i++) {
        var slot_attr = _lumen_is_text_node(kids[i]) ? '' : (_lumen_u2n(_lumen_get_attr(kids[i], 'slot')) || '');
        if (slot_attr === name) out.push(kids[i]);
    }
    return out;
}

// Flat-tree text runs: [{nid, start}], `text` is their concatenation.
function _lumen_find_collect() {
    var modal = -1;
    for (var m = _lumen_modal_dialog_nids.length - 1; m >= 0; m--) {
        if (_lumen_has_attr(_lumen_modal_dialog_nids[m], 'open')) { modal = _lumen_modal_dialog_nids[m]; break; }
    }
    var runs = [];
    var text = '';
    function walk(nid, inModal, depth) {
        if (depth > 512) return;
        if (_lumen_is_comment_node(nid)) return;
        if (_lumen_is_text_node(nid)) {
            if (modal !== -1 && !inModal) return;
            var data = _lumen_get_text_content(nid);
            if (data.length === 0) return;
            runs.push({ nid: nid, start: text.length });
            text += data;
            return;
        }
        var tag = (_lumen_get_tag_name(nid) || '').toUpperCase();
        if (tag !== '') {
            if (_LUMEN_FIND_SKIP_TAGS[tag] === 1) return;
            if (_lumen_has_attr(nid, 'inert') || _lumen_has_attr(nid, 'hidden')) return;
            if (_lumen_get_computed_style(nid, 'display') === 'none') return;
            if (tag === 'DIALOG' && !_lumen_has_attr(nid, 'open')) return;
        }
        if (nid === modal) inModal = true;
        var kids = null;
        var sr = tag !== '' ? _lumen_u2n(_lumen_get_shadow_root(nid)) : null;
        if (sr !== null) {
            kids = _lumen_get_children(sr);
        } else if (tag === 'SLOT') {
            var assigned = _lumen_find_slot_assigned(nid);
            kids = (assigned !== null && assigned.length > 0) ? assigned : _lumen_get_children(nid);
        } else {
            kids = _lumen_get_children(nid);
        }
        for (var i = 0; i < kids.length; i++) walk(kids[i], inModal, depth + 1);
    }
    walk(_lumen_root_nid, false, 0);
    return { runs: runs, text: text };
}

// Global offset → [nid, offset]; `atEnd` prefers the end of the previous run
// at a boundary so a selection never ends at offset 0 of the next node.
function _lumen_find_locate(runs, pos, atEnd) {
    for (var i = runs.length - 1; i >= 0; i--) {
        var r = runs[i];
        if (pos > r.start || (!atEnd && pos === r.start)) {
            return [r.nid, pos - r.start];
        }
    }
    return runs.length > 0 ? [runs[0].nid, 0] : null;
}

// Selection boundary → global offset, or -1 if it is not in any run.
function _lumen_find_offset_of(runs, nid, off) {
    for (var i = 0; i < runs.length; i++) {
        if (runs[i].nid === nid) return runs[i].start + off;
    }
    return -1;
}

window.find = function(string, caseSensitive, backwards, wrapAround) {
    var needle = (string === undefined || string === null) ? '' : String(string);
    if (needle.length === 0) return false;
    var c = _lumen_find_collect();
    if (c.runs.length === 0) return false;
    var hay = c.text;
    if (!caseSensitive) {
        var lh = hay.toLowerCase(), ln = needle.toLowerCase();
        // Only fold when folding keeps offsets aligned with the DOM text.
        if (lh.length === hay.length && ln.length === needle.length) { hay = lh; needle = ln; }
    }
    var from = backwards ? hay.length : 0;
    var s = _lumen_get_selection();
    if (s) {
        var a = _lumen_find_offset_of(c.runs, s[0], s[1]);
        var f = _lumen_find_offset_of(c.runs, s[2], s[3]);
        if (a !== -1 && f !== -1) from = backwards ? Math.min(a, f) : Math.max(a, f);
    }
    var at;
    if (backwards) {
        at = from - needle.length >= 0 ? hay.lastIndexOf(needle, from - needle.length) : -1;
        if (at === -1 && wrapAround) at = hay.lastIndexOf(needle);
    } else {
        at = hay.indexOf(needle, from);
        if (at === -1 && wrapAround) at = hay.indexOf(needle);
    }
    if (at === -1) return false;
    var st = _lumen_find_locate(c.runs, at, false);
    var en = _lumen_find_locate(c.runs, at + needle.length, true);
    if (st && en) _lumen_set_selection(st[0], st[1], en[0], en[1]);
    return true;
};

// HTML LS §obsolete (BUG-606): `window.captureEvents()`/`releaseEvents()` are
// historical no-ops kept only so old feature-detection code calling them
// unconditionally doesn't die on `is not a function`.
window.captureEvents = function() {};
window.releaseEvents = function() {};

// ── Declarative IDL attribute reflection (HTML LS §2.6.1, BUG-383) ───────────
// Until this block the live-element factory hand-listed the few reflected
// attributes some earlier fix happened to need (`value`, `name`, `type`,
// `checked`, `src`) — so `a.href`, `input.disabled`, `textarea.rows` and forty
// more were plain `undefined`, and every new one meant editing the factory
// again. Reflection is a mechanical mapping «IDL name ↔ content attribute ↔
// type», so it is written here once as a table and installed through one
// generic accessor pair per kind, onto the *interface prototypes* rather than
// onto every instance: adding an attribute is now a single table row, and the
// properties cost nothing per element (which is also why they no longer show up
// in `Object.getOwnPropertyNames(el)` — BUG-367's complaint).
//
// Kinds, per HTML LS §2.6.1 «reflecting content attributes in IDL attributes»:
//   string — DOMString; absent → ''
//   bool   — boolean; presence of the attribute
//   long   — long; absent or unparseable → `extra` (the default)
//   ulong  — unsigned long; absent, negative or unparseable → `extra`
//   url    — DOMString reflecting a URL; the getter returns the value resolved
//            against the document base URL, the setter stores it verbatim
//   enum   — limited to known values; `extra` = { def: <default>, keys: [...] }.
//            The spec distinguishes a missing-value default from an
//            invalid-value default; the two coincide for every attribute in the
//            table below, so one `def` covers both.
//   tristate-bool — `hidden`-shaped: getter returns `false`/`true`/`"until-found"`,
//            setter takes a boolean-ish value or the case-insensitive string
//            "until-found" (BUG-594).
//   onoff-bool — `autocorrect`-shaped (HTML LS §4.10.20.1): getter is `true`
//            unless the attribute is present and case-insensitively "off"
//            (missing or any other value, incl. invalid, means "on"); setter
//            takes `ToBoolean(v)` and writes the keyword "on"/"off" (BUG-595).
//            Element-tree/form-owner autocorrection inheritance (HTML LS
//            §4.10.20.1 step 2 onward) and the input-type exclusion list are
//            not implemented -- only the element's own attribute is read.

// HTML LS §4.2.3 «document base URL»: the `href` of the first <base> element
// resolved against the document URL, falling back to the document URL itself.
// Also the value behind the script-visible `Node.baseURI` (BUG-377): the
// accessor on `Node.prototype` (and the own copies on the four prototype-less
// node literals) delegate here, so the two can never disagree.
function _lumen_document_base_url() {
    var docUrl = '';
    try {
        if (typeof location !== 'undefined' && location.href) docUrl = String(location.href);
    } catch (e) {}
    // about:blank/about:srcdoc наследуют базовый URL документа-создателя
    // (HTML LS §4.2.3): у начального iframe без src `location.href` —
    // 'about:blank', и относительные адреса (src у <script>, только что
    // записанного document.write'ом) иначе не разрешаются — fetch падал с
    // network error (WPT execution-timing 070/071, include-6.js). Читаем
    // URL ближайшего предка через бридж (`_lumen_f_url` гейтован
    // accessible — у opaque-sandbox about:blank вернёт '' и наследования
    // не будет, как в Chrome). Только PARENT_BID: создатель — родитель,
    // не top (у фрейма глубины ≥ 2 это разные документы).
    if (docUrl.indexOf('about:') === 0 && typeof _lumen_f_url === 'function') {
        var inherited = '';
        try { inherited = String(_lumen_f_url(0xFFFFFFFF) || ''); } catch (e) {}
        if (inherited && inherited.indexOf('about:') !== 0) docUrl = inherited;
    }
    var baseEl = null;
    try { baseEl = document.querySelector('base'); } catch (e) {}
    if (baseEl) {
        var h = baseEl.getAttribute('href');
        if (h !== null && h !== undefined && String(h) !== '') {
            return _url_resolve(String(h), docUrl);
        }
    }
    return docUrl;
}

// «Reflect a URL» steps: an absent or empty attribute reflects as '' (NOT as the
// document URL), anything else is resolved against the document base URL.
// BUG-1775: this is an «encoding parse a URL» — the query percent-encodes with
// the document's encoding, so it goes through `_url_resolve_doc`, not the
// plain UTF-8 `_url_resolve` (`new URL()` semantics would give `?%C3%BF`
// where a windows-1252 document must reflect `?%FF`).
function _lumen_reflect_url(nid, attr) {
    var v = _lumen_u2n(_lumen_get_attr(nid, attr));
    if (v === null || String(v) === '') return '';
    return _url_resolve_doc(String(v), _lumen_document_base_url());
}

// The node id behind a reflection receiver, or -1 when the accessor was called
// on something that is not a live element (`HTMLInputElement.prototype.disabled`
// read directly off the prototype, a detached literal, …).
function _lumen_reflect_nid(self) {
    var n = (self === null || self === undefined) ? undefined : self.__nid__;
    return (n === null || n === undefined) ? -1 : n;
}

function _lumen_define_reflection(proto, entry) {
    var idl = entry[0], attr = entry[1], kind = entry[2], extra = entry[3];
    var get, set;
    if (kind === 'bool') {
        get = function() {
            var n = _lumen_reflect_nid(this);
            return n === -1 ? false : _lumen_has_attr(n, attr);
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            if (v) _lumen_set_attr(n, attr, ''); else _lumen_remove_attr(n, attr);
        };
    } else if (kind === 'long' || kind === 'ulong') {
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return extra;
            var p = _lumen_parse_integer(_lumen_u2n(_lumen_get_attr(n, attr)));
            if (p === null) return extra;
            var lo = (kind === 'ulong') ? 0 : _LUMEN_LONG_MIN;
            if (p < lo || p > _LUMEN_LONG_MAX) return extra;
            return p;
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            var p = Number(v);
            p = isFinite(p) ? Math.trunc(p) : 0;
            var lo = (kind === 'ulong') ? 0 : _LUMEN_LONG_MIN;
            if (p < lo || p > _LUMEN_LONG_MAX) p = extra;
            _lumen_set_attr(n, attr, String(p));
        };
    } else if (kind === 'url') {
        get = function() {
            var n = _lumen_reflect_nid(this);
            return n === -1 ? '' : _lumen_reflect_url(n, attr);
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n !== -1) _lumen_set_attr(n, attr, String(v));
        };
    } else if (kind === 'url-scripturl') {
        // TRUSTEDTYPES-1 срез 3: the one IDL-property URL reflection that is
        // also a TT L2 §4.4 sink table entry (`HTMLScriptElement.src`) —
        // property assignment must be checked the same way `setAttribute`
        // is, since it writes the attribute directly rather than going
        // through the generic `setAttribute` wrapper above.
        get = function() {
            var n = _lumen_reflect_nid(this);
            return n === -1 ? '' : _lumen_reflect_url(n, attr);
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            var s = (typeof _lumen_tt_get_compliant_script_url === 'function')
                ? _lumen_tt_get_compliant_script_url(v, 'HTMLScriptElement src')
                : String(v);
            _lumen_set_attr(n, attr, s);
        };
    } else if (kind === 'html-string') {
        // TRUSTEDTYPES-1 срез 3: `HTMLIFrameElement.srcdoc` (TT §4.4 sink
        // table). Unlike `innerHTML`/`outerHTML` this is a plain DOMString
        // IDL attribute (no `[LegacyNullToEmptyString]`), so a bare `null`
        // stringifies to the literal text "null" once a default policy makes
        // string assignment legal at all — matching
        // `block-string-assignment-to-HTMLIFrameElement-srcdoc.html`.
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return '';
            var v = _lumen_u2n(_lumen_get_attr(n, attr));
            return v !== null ? String(v) : '';
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            var s = (typeof _lumen_tt_get_compliant_html === 'function')
                ? _lumen_tt_get_compliant_html(v, 'HTMLIFrameElement srcdoc', false)
                : String(v);
            _lumen_set_attr(n, attr, s);
        };
    } else if (kind === 'tristate-bool') {
        // HTML LS §3.2.6.2 "hidden" -- getter returns `false` (attribute
        // absent), `true` (attribute present, any value other than an ASCII
        // case-insensitive "until-found"), or the string "until-found".
        // Setter: a real JS string matching "until-found" case-insensitively
        // sets that value verbatim; anything else follows ToBoolean(v) --
        // true removes/sets the attribute to '' the same way plain `bool`
        // reflection already does, false removes it (BUG-594).
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return false;
            if (!_lumen_has_attr(n, attr)) return false;
            var v = _lumen_u2n(_lumen_get_attr(n, attr));
            if (v !== null && String(v).toLowerCase() === 'until-found') return 'until-found';
            return true;
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            if (typeof v === 'string' && v.toLowerCase() === 'until-found') {
                _lumen_set_attr(n, attr, 'until-found');
            } else if (v) {
                _lumen_set_attr(n, attr, '');
            } else {
                _lumen_remove_attr(n, attr);
            }
        };
    } else if (kind === 'onoff-bool') {
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return true;
            var v = _lumen_u2n(_lumen_get_attr(n, attr));
            return !(v !== null && String(v).toLowerCase() === 'off');
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n !== -1) _lumen_set_attr(n, attr, v ? 'on' : 'off');
        };
    } else if (kind === 'enum') {
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return extra.def;
            var v = _lumen_u2n(_lumen_get_attr(n, attr));
            if (v === null) return extra.def;
            v = String(v).toLowerCase();
            for (var i = 0; i < extra.keys.length; i++) if (extra.keys[i] === v) return v;
            return extra.def;
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n !== -1) _lumen_set_attr(n, attr, String(v));
        };
    } else if (kind === 'string-null2empty') {
        // `[LegacyNullToEmptyString] DOMString` (BUG-607's `HTMLBodyElement`
        // legacy color attributes) -- a bare `null` becomes '' rather than the
        // literal string "null" the plain 'string' kind below would store.
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return '';
            var v = _lumen_u2n(_lumen_get_attr(n, attr));
            return v !== null ? String(v) : '';
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n !== -1) _lumen_set_attr(n, attr, v === null ? '' : String(v));
        };
    } else {
        get = function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return '';
            var v = _lumen_u2n(_lumen_get_attr(n, attr));
            return v !== null ? String(v) : '';
        };
        set = function(v) {
            var n = _lumen_reflect_nid(this);
            if (n !== -1) _lumen_set_attr(n, attr, String(v));
        };
    }
    Object.defineProperty(proto, idl, { get: get, set: set, enumerable: true, configurable: true });
}

function _lumen_install_reflection(proto, entries) {
    if (!proto) return;
    for (var i = 0; i < entries.length; i++) _lumen_define_reflection(proto, entries[i]);
}

// Interfaces the tag→prototype table (BUG-322) did not carry yet. Without them
// `<area>`/`<optgroup>`/`<fieldset>`/… would fall back to `HTMLElement.prototype`
// and their reflected attributes would land on every element instead. Same shape
// as the generated block next to `HTMLElement` further up.
['HTMLAreaElement','HTMLOptGroupElement','HTMLFieldSetElement','HTMLLegendElement',
 'HTMLSourceElement','HTMLTrackElement','HTMLTimeElement','HTMLBaseElement',
 'HTMLOutputElement','HTMLDetailsElement','HTMLEmbedElement','HTMLObjectElement',
 'HTMLSlotElement','HTMLDataElement','HTMLQuoteElement','HTMLModElement',
 'HTMLProgressElement','HTMLMeterElement','HTMLMapElement','HTMLPictureElement',
 'HTMLTableColElement','HTMLTableCaptionElement','HTMLDListElement','HTMLMenuElement',
 // BUG-854: `<frame>` is obsolete but still parsed and still interface-bearing
 // (HTML LS §16.3.3), while `<frameset>` next door already had its interface.
 'HTMLFrameElement',
 // BUG-605: obsolete `<marquee>` (HTML LS §obsolete) -- deliberately no
 // `onstart`/`onfinish`/`onbounce` event handler IDL attributes (the spec
 // requires the interface to omit them; this engine never fires those events
 // at all, so omission is free).
 'HTMLMarqueeElement'
].forEach(function(_name) {
    if (_name in globalThis) return;
    var _ctor = function() { throw new TypeError('Illegal constructor'); };
    Object.defineProperty(_ctor, 'name', { value: _name, configurable: true });
    _ctor.prototype = Object.create(HTMLElement.prototype);
    _ctor.prototype.constructor = _ctor;
    _lumen_idl_tag(_ctor, _name);
    globalThis[_name] = _ctor;
});
_lumen_html_tag_prototypes['AREA']      = HTMLAreaElement;
_lumen_html_tag_prototypes['OPTGROUP']  = HTMLOptGroupElement;
_lumen_html_tag_prototypes['FIELDSET']  = HTMLFieldSetElement;
_lumen_html_tag_prototypes['LEGEND']    = HTMLLegendElement;
_lumen_html_tag_prototypes['SOURCE']    = HTMLSourceElement;
_lumen_html_tag_prototypes['TRACK']     = HTMLTrackElement;
_lumen_html_tag_prototypes['TIME']      = HTMLTimeElement;
_lumen_html_tag_prototypes['BASE']      = HTMLBaseElement;
_lumen_html_tag_prototypes['OUTPUT']    = HTMLOutputElement;
_lumen_html_tag_prototypes['DETAILS']   = HTMLDetailsElement;
_lumen_html_tag_prototypes['EMBED']     = HTMLEmbedElement;
_lumen_html_tag_prototypes['OBJECT']    = HTMLObjectElement;
_lumen_html_tag_prototypes['SLOT']      = HTMLSlotElement;
_lumen_html_tag_prototypes['DATA']      = HTMLDataElement;
_lumen_html_tag_prototypes['Q']          = HTMLQuoteElement;
_lumen_html_tag_prototypes['BLOCKQUOTE'] = HTMLQuoteElement;
_lumen_html_tag_prototypes['INS']       = HTMLModElement;
_lumen_html_tag_prototypes['DEL']       = HTMLModElement;
_lumen_html_tag_prototypes['PROGRESS']  = HTMLProgressElement;
_lumen_html_tag_prototypes['METER']     = HTMLMeterElement;
_lumen_html_tag_prototypes['MAP']       = HTMLMapElement;
_lumen_html_tag_prototypes['PICTURE']   = HTMLPictureElement;
_lumen_html_tag_prototypes['COL']       = HTMLTableColElement;
_lumen_html_tag_prototypes['COLGROUP']  = HTMLTableColElement;
_lumen_html_tag_prototypes['CAPTION']   = HTMLTableCaptionElement;
_lumen_html_tag_prototypes['DL']        = HTMLDListElement;
_lumen_html_tag_prototypes['MENU']      = HTMLMenuElement;
_lumen_html_tag_prototypes['FRAME']     = HTMLFrameElement;
_lumen_html_tag_prototypes['MARQUEE']   = HTMLMarqueeElement;

// `referrerpolicy` shares one keyword set across <a>/<area>/<img>/<iframe>/…
var _LUMEN_REFERRER_POLICY = { def: '', keys: [
    'no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin',
    'strict-origin', 'origin-when-cross-origin', 'strict-origin-when-cross-origin',
    'unsafe-url'] };

// `fetchpriority` (HTML LS §2.5.3) shares one keyword set across
// <img>/<script>/<link>/<iframe> -- unknown/missing values are the empty
// state, which maps back to 'auto'.
var _LUMEN_FETCH_PRIORITY = { def: 'auto', keys: ['high', 'low', 'auto'] };

// `loading` (HTML LS §4.8.11 / §2.6.6.9) shares one keyword set across
// <img>/<iframe> -- unknown/missing values fall back to 'eager' (BUG-925:
// was reflected as plain 'string', so an invalid value like `getAttribute`
// read back verbatim through the IDL getter too instead of normalizing).
var _LUMEN_LOADING = { def: 'eager', keys: ['lazy', 'eager'] };

// Global attributes (HTML LS §3.2.6) — every HTML element has them.
// `id`, `className`, `slot` and `draggable` stay own properties on the wrapper
// (they predate this table and carry extra behaviour), so they are not repeated.
_lumen_install_reflection(HTMLElement.prototype, [
    ['title',          'title',          'string'],
    ['lang',           'lang',           'string'],
    ['dir',            'dir',            'enum',   { def: '', keys: ['ltr', 'rtl', 'auto'] }],
    ['hidden',         'hidden',         'tristate-bool'],
    ['inert',          'inert',          'bool'],
    ['accessKey',      'accesskey',      'string'],
    ['autocapitalize', 'autocapitalize', 'string'],
    ['enterKeyHint',   'enterkeyhint',   'string'],
    ['inputMode',      'inputmode',      'string'],
    ['nonce',          'nonce',          'string'],
    // WHATWG "heading level" draft (whatwg/html#11086, BUG-1023): the
    // `:heading(n)` CSS pseudo-class reads these same content attributes
    // directly off the DOM (lumen-layout matcher), not through this
    // reflection — but a negative `headingOffset` set via the IDL property
    // must clamp to 0 exactly like a negative content-attribute value does
    // for `:heading`, hence `ulong` (not `long`).
    ['headingOffset',  'headingoffset',  'ulong', 0],
    ['headingReset',   'headingreset',   'bool'],
    ['autocorrect',    'autocorrect',    'onoff-bool'],
]);

// `writingSuggestions` (HTML LS §4.10.20.2) is a tristate enumerated
// attribute ("true"/"false", any other own value invalid) whose *effective*
// value inherits up the element tree when the element's own attribute is
// absent or invalid -- unlike every entry in the table above, so it cannot go
// through the generic kind dispatch (BUG-595). The getter walks `parentElement`
// (which already stops at the document per BUG-557) until it finds an
// ancestor with a valid own value, defaulting to "true" at the root. The
// setter is a plain string reflect: HTML LS defines this IDL attribute as
// "limited to only known values" only for the *getter* -- writing an invalid
// string still lands on the content attribute verbatim (confirmed by
// `writingsuggestions.html`'s `testSetAttributeDirectly('foo', ...)` cases).
Object.defineProperty(HTMLElement.prototype, 'writingSuggestions', {
    get: function() {
        var el = this;
        while (el) {
            var n = _lumen_reflect_nid(el);
            if (n !== -1) {
                var v = _lumen_u2n(_lumen_get_attr(n, 'writingsuggestions'));
                if (v !== null) {
                    v = String(v).toLowerCase();
                    if (v === 'true' || v === '') return 'true';
                    if (v === 'false') return 'false';
                }
            }
            el = el.parentElement;
        }
        return 'true';
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n !== -1) _lumen_set_attr(n, 'writingsuggestions', String(v));
    },
    enumerable: true, configurable: true,
});

_lumen_install_reflection(HTMLAnchorElement.prototype, [
    ['href',           'href',           'url'],
    ['target',         'target',         'string'],
    ['download',       'download',       'string'],
    ['rel',            'rel',            'string'],
    ['hreflang',       'hreflang',       'string'],
    ['type',           'type',           'string'],
    ['ping',           'ping',           'string'],
    ['referrerPolicy', 'referrerpolicy', 'enum',   _LUMEN_REFERRER_POLICY],
]);

_lumen_install_reflection(HTMLAreaElement.prototype, [
    ['href',           'href',           'url'],
    ['alt',            'alt',            'string'],
    ['coords',         'coords',         'string'],
    ['shape',          'shape',          'string'],
    ['target',         'target',         'string'],
    ['download',       'download',       'string'],
    ['rel',            'rel',            'string'],
    ['ping',           'ping',           'string'],
    ['referrerPolicy', 'referrerpolicy', 'enum',   _LUMEN_REFERRER_POLICY],
]);

// HTML LS §4.6.3 `HTMLHyperlinkElementUtils` mixin (BUG-356 part 2 — part 1,
// `href` reflection above, was already wired). Every accessor reads through to
// the live `href` content attribute (resolved against the document base URL)
// on each call rather than caching, since element wrappers are interned per
// nid (`_lumen_element_wrappers`) and outlive attribute mutations.
function _lumen_hyperlink_url_get(self) {
    var n = _lumen_reflect_nid(self);
    if (n === -1) return null;
    var abs = _lumen_reflect_url(n, 'href');
    if (abs === '') return null;
    return _lumen_parse_url(abs);
}
// Decompose the current href, let `mutate` edit the parts, re-serialize and
// write the result back to the `href` attribute. Per spec, setting a part
// when the element has no href (or isn't live) is a no-op.
function _lumen_hyperlink_url_set(self, mutate) {
    var n = _lumen_reflect_nid(self);
    if (n === -1) return;
    var abs = _lumen_reflect_url(n, 'href');
    if (abs === '') return;
    var p = _lumen_parse_url(abs);
    mutate(p);
    var creds = '';
    if (p.username || p.password) creds = p.username + (p.password ? ':' + p.password : '') + '@';
    var authority = creds + p.hostname + (p.port ? ':' + p.port : '');
    _lumen_set_attr(n, 'href', p.protocol + '//' + authority + (p.pathname || '/') + (p.search || '') + (p.hash || ''));
}
function _lumen_install_hyperlink_utils(proto) {
    function part(idl, mutate) {
        Object.defineProperty(proto, idl, {
            get: function() { var p = _lumen_hyperlink_url_get(this); return p ? p[idl] : ''; },
            set: function(v) { _lumen_hyperlink_url_set(this, function(p) { mutate(p, String(v)); }); },
            enumerable: true, configurable: true
        });
    }
    part('protocol', function(p, v) { p.protocol = v.replace(/:.*$/, '') + ':'; });
    part('hostname', function(p, v) { p.hostname = v.split(':')[0].split('/')[0]; });
    part('host',     function(p, v) {
        var idx = v.indexOf(':');
        p.hostname = idx >= 0 ? v.slice(0, idx) : v;
        p.port     = idx >= 0 ? v.slice(idx + 1) : '';
    });
    part('port',     function(p, v) { p.port = v.replace(/\D/g, ''); });
    part('pathname', function(p, v) { p.pathname = v.charAt(0) === '/' ? v : '/' + v; });
    part('search',   function(p, v) { p.search = v && v.charAt(0) !== '?' ? '?' + v : v; });
    part('hash',     function(p, v) { p.hash = v && v.charAt(0) !== '#' ? '#' + v : v; });
    Object.defineProperty(proto, 'origin', {
        get: function() { var p = _lumen_hyperlink_url_get(this); return p ? p.origin : ''; },
        enumerable: true, configurable: true
    });
    // Credentials come out of the same parse as the other components (BUG-375
    // taught `_lumen_parse_url` about userinfo), so these are real accessors
    // rather than the inert stubs they used to be.
    part('username', function(p, v) { p.username = _lumen_url_userinfo_encode(v); });
    part('password', function(p, v) { p.password = _lumen_url_userinfo_encode(v); });
}
_lumen_install_hyperlink_utils(HTMLAnchorElement.prototype);
_lumen_install_hyperlink_utils(HTMLAreaElement.prototype);

_lumen_install_reflection(HTMLInputElement.prototype, [
    ['type',           'type',           'enum',   { def: 'text', keys: [
        'button', 'checkbox', 'color', 'date', 'datetime-local', 'email', 'file',
        'hidden', 'image', 'month', 'number', 'password', 'radio', 'range',
        'reset', 'search', 'submit', 'tel', 'text', 'time', 'url', 'week'] }],
    ['name',           'name',           'string'],
    ['disabled',       'disabled',       'bool'],
    ['readOnly',       'readonly',       'bool'],
    ['required',       'required',       'bool'],
    ['multiple',       'multiple',       'bool'],
    ['placeholder',    'placeholder',    'string'],
    ['pattern',        'pattern',        'string'],
    ['accept',         'accept',         'string'],
    ['alt',            'alt',            'string'],
    ['autocomplete',   'autocomplete',   'string'],
    ['capture',        'capture',        'enum',   { def: '', keys: ['user', 'environment'] }],
    ['min',            'min',            'string'],
    ['max',            'max',            'string'],
    ['step',           'step',           'string'],
    ['src',            'src',            'url'],
    ['dirName',        'dirname',        'string'],
    ['maxLength',      'maxlength',      'long',   -1],
    ['minLength',      'minlength',      'long',   -1],
    ['size',           'size',           'ulong',  20],
    ['defaultValue',   'value',          'string'],
    // BUG-444: `checked` itself is not plain reflection — it is the current
    // checkedness (`Document::dirty_checkedness`, custom accessor elsewhere)
    // — but `defaultChecked` genuinely is: the `checked` content attribute
    // IS the default, same shape as `defaultSelected` below.
    ['defaultChecked', 'checked',        'bool'],
    ['formAction',     'formaction',     'url'],
    ['formEnctype',    'formenctype',    'string'],
    ['formMethod',     'formmethod',     'enum',   { def: '', keys: ['get', 'post', 'dialog'] }],
    ['formTarget',     'formtarget',     'string'],
    ['formNoValidate', 'formnovalidate', 'bool'],
]);

// HTMLInputElement `type` is not plain enum reflection: changing it re-runs
// the NEW state's value sanitization algorithm over the current value
// (HTML LS §4.10.5.3.10), re-anchors the selection when selectability flips,
// and clears badInput when leaving `number`. Defined after the reflection
// table so it wins over the generic enum accessor.
(function() {
    var KEYS = ['button', 'checkbox', 'color', 'date', 'datetime-local', 'email',
        'file', 'hidden', 'image', 'month', 'number', 'password', 'radio', 'range',
        'reset', 'search', 'submit', 'tel', 'text', 'time', 'url', 'week'];
    function canonical(n) {
        var v = _lumen_u2n(_lumen_get_attr(n, 'type'));
        if (v === null) return 'text';
        v = String(v).toLowerCase();
        for (var i = 0; i < KEYS.length; i++) if (KEYS[i] === v) return v;
        return 'text';
    }
    Object.defineProperty(HTMLInputElement.prototype, 'type', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return 'text';
            return canonical(n);
        },
        set: function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            var wasSelectable = _lumen_selection_applies(n);
            _lumen_set_attr(n, 'type', String(v));
            var nowSelectable = _lumen_selection_applies(n);
            // §4.10.5.3.10: the new state's value sanitization algorithm
            // re-runs over the current (dirty) value.
            var dv = _lumen_u2n(_lumen_get_dirty_value(n));
            if (dv !== null) {
                var sv = _lumen_input_sanitize_value(n, String(dv));
                _lumen_set_dirty_value(n, sv);
            }
            if (canonical(n) !== 'number') delete _bad_input_values[n];
            // Non-selectable → selectable: the selection API reports 0,0
            // with the platform default direction (HTML LS §4.10.5.4).
            if (!wasSelectable && nowSelectable) {
                // Native write only — a `type` change is not a user selection
                // gesture, so no `select` event is queued (§4.10.5.4 step 4
                // applies to the selection APIs, not state transitions).
                _lumen_set_text_selection_native(n, 0, 0, 0);
            }
        },
        enumerable: true, configurable: true
    });
})();

_lumen_install_reflection(HTMLTextAreaElement.prototype, [
    ['name',           'name',           'string'],
    ['disabled',       'disabled',       'bool'],
    ['readOnly',       'readonly',       'bool'],
    ['required',       'required',       'bool'],
    ['placeholder',    'placeholder',    'string'],
    ['autocomplete',   'autocomplete',   'string'],
    ['dirName',        'dirname',        'string'],
    ['wrap',           'wrap',           'string'],
    ['rows',           'rows',           'ulong',  2],
    ['cols',           'cols',           'ulong',  20],
    ['maxLength',      'maxlength',      'long',   -1],
    ['minLength',      'minlength',      'long',   -1],
]);

_lumen_install_reflection(HTMLSelectElement.prototype, [
    ['name',           'name',           'string'],
    ['disabled',       'disabled',       'bool'],
    ['required',       'required',       'bool'],
    ['multiple',       'multiple',       'bool'],
    ['autocomplete',   'autocomplete',   'string'],
    ['size',           'size',           'ulong',  0],
]);

_lumen_install_reflection(HTMLOptionElement.prototype, [
    ['disabled',        'disabled',      'bool'],
    ['defaultSelected', 'selected',      'bool'],
]);

_lumen_install_reflection(HTMLOptGroupElement.prototype, [
    ['disabled',       'disabled',       'bool'],
    ['label',          'label',          'string'],
]);

_lumen_install_reflection(HTMLButtonElement.prototype, [
    ['name',           'name',           'string'],
    ['disabled',       'disabled',       'bool'],
    ['formAction',     'formaction',     'url'],
    ['formEnctype',    'formenctype',    'string'],
    ['formMethod',     'formmethod',     'enum',   { def: '', keys: ['get', 'post', 'dialog'] }],
    ['formTarget',     'formtarget',     'string'],
    ['formNoValidate', 'formnovalidate', 'bool'],
]);

// `type` is NOT a plain enum reflection (BUG-582): HTML LS §4.10.5.1 says the
// missing/invalid-value default is "button", not "submit", when the button
// carries a `command` or `commandfor` content attribute at all (regardless of
// whether that attribute's own value is valid) — the Invoker Commands API
// opts a button out of the implicit submit behaviour so a plain `<button
// commandfor=x>` doesn't also submit its form. `button-type-reflection.html`
// pins this exact interaction.
Object.defineProperty(HTMLButtonElement.prototype, 'type', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return 'submit';
        var v = _lumen_u2n(_lumen_get_attr(n, 'type'));
        if (v !== null) {
            var lv = String(v).toLowerCase();
            if (lv === 'submit' || lv === 'reset' || lv === 'button') return lv;
        }
        if (_lumen_has_attr(n, 'command') || _lumen_has_attr(n, 'commandfor')) return 'button';
        return 'submit';
    },
    set: function(v) { var n = _lumen_reflect_nid(this); if (n !== -1) _lumen_set_attr(n, 'type', String(v)); },
    enumerable: true, configurable: true,
});

// Known Invoker Commands keywords (HTML LS §4.10.9.1). Anything else is only
// valid as a "custom command" when it starts with two hyphen-minus characters
// (author-defined, case preserved); everything not matching either shape
// reflects as the empty string, same as an absent/invalid enumerated
// attribute. The audio/video/details/fullscreen/scroll/input-number commands
// from the still-`.tentative.` half of the spec are deliberately not wired up
// here — WPT keeps their tests in separate `.tentative.html` files.
var _LUMEN_COMMAND_KEYWORDS = ['show-modal', 'close', 'request-close', 'show-popover', 'hide-popover', 'toggle-popover'];
var _LUMEN_DIALOG_COMMANDS  = { 'show-modal': 1, 'close': 1, 'request-close': 1 };
var _LUMEN_POPOVER_COMMANDS = { 'show-popover': 1, 'hide-popover': 1, 'toggle-popover': 1 };

function _lumen_normalize_command(raw) {
    if (raw === null || raw === undefined) return '';
    var v = String(raw);
    if (v.length === 0) return '';
    var lv = v.toLowerCase();
    for (var i = 0; i < _LUMEN_COMMAND_KEYWORDS.length; i++) {
        if (_LUMEN_COMMAND_KEYWORDS[i] === lv) return lv;
    }
    if (v.length >= 2 && v.charAt(0) === '-' && v.charAt(1) === '-') return v;
    return '';
}

Object.defineProperty(HTMLButtonElement.prototype, 'command', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return '';
        return _lumen_normalize_command(_lumen_u2n(_lumen_get_attr(n, 'command')));
    },
    set: function(v) { var n = _lumen_reflect_nid(this); if (n !== -1) _lumen_set_attr(n, 'command', String(v)); },
    enumerable: true, configurable: true,
});

// DOM LS §4.4 shadow-including reachability, restricted to the one direction
// the Invoker Commands API actually allows an explicit `commandForElement` to
// cross: OUT of a shadow tree (a button rendered inside a shadow root may
// target an element in the enclosing light DOM, since the shadow tree already
// has visibility outward through its own host chain) but never INTO one the
// invoker has no standing to reach (a light-DOM button pointing at a
// descendant's shadow root) — `interface.html`'s "does not reflect ... inside
// shadowroot" case.
function _lumen_command_target_reachable(sourceNid, targetNid) {
    var cur = targetNid, guard = 0;
    while (guard++ < 1024) {
        var p = _lumen_u2n(_lumen_get_parent(cur));
        if (p === null) break;
        cur = p;
    }
    if (_lumen_u2n(_lumen_get_shadow_root_host(cur)) === null) return true; // ordinary document tree
    var s = sourceNid;
    guard = 0;
    while (s !== null && s !== undefined && guard++ < 1024) {
        if (s === cur) return true;
        var sp = _lumen_u2n(_lumen_get_parent(s));
        if (sp === null) sp = _lumen_u2n(_lumen_get_shadow_root_host(s));
        s = sp;
    }
    return false;
}

// `commandForElement` is an explicit-attr-element reference (same shape as
// `popoverTargetElement`/`ariaActiveDescendantElement` elsewhere in the spec):
// once set via the IDL property it wins over the `commandfor` content
// attribute, which is simultaneously forced to `""` so `getAttribute` still
// reports "set" (`interface.html`). Keyed by the (interned, stable-by-nid)
// wrapper object rather than an expando so it never becomes an own enumerable
// property of the element.
var _LUMEN_COMMAND_FOR_EXPLICIT = new WeakMap();

Object.defineProperty(HTMLButtonElement.prototype, 'commandForElement', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        if (_LUMEN_COMMAND_FOR_EXPLICIT.has(this)) {
            var explicit = _LUMEN_COMMAND_FOR_EXPLICIT.get(this);
            if (explicit === null || explicit.__nid__ === undefined) return null;
            return _lumen_command_target_reachable(n, explicit.__nid__) ? explicit : null;
        }
        var idStr = _lumen_u2n(_lumen_get_attr(n, 'commandfor'));
        if (idStr === null || idStr === '') return null;
        var targetNid = _lumen_u2n(_lumen_get_element_by_id(String(idStr)));
        return targetNid === null ? null : _lumen_make_element(targetNid);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        if (v !== null && !(v && typeof v === 'object' && v.__nid__ !== undefined && v.nodeType === 1)) {
            throw new TypeError("Failed to set the 'commandForElement' property on 'HTMLButtonElement': "
                + "the provided value is not of type 'Element'.");
        }
        _LUMEN_COMMAND_FOR_EXPLICIT.set(this, v);
        _lumen_set_attr(n, 'commandfor', '');
    },
    enumerable: true, configurable: true,
});

_lumen_install_reflection(HTMLFormElement.prototype, [
    ['name',           'name',           'string'],
    ['action',         'action',         'url'],
    ['method',         'method',         'enum',   { def: 'get', keys: ['get', 'post', 'dialog'] }],
    ['enctype',        'enctype',        'string'],
    ['encoding',       'enctype',        'string'],
    ['target',         'target',         'string'],
    ['acceptCharset',  'accept-charset', 'string'],
    ['autocomplete',   'autocomplete',   'string'],
    ['rel',            'rel',            'string'],
    ['noValidate',     'novalidate',     'bool'],
]);

_lumen_install_reflection(HTMLFieldSetElement.prototype, [
    ['name',           'name',           'string'],
    ['disabled',       'disabled',       'bool'],
]);

_lumen_install_reflection(HTMLLabelElement.prototype, [
    ['htmlFor',        'for',            'string'],
]);

_lumen_install_reflection(HTMLOutputElement.prototype, [
    ['name',           'name',           'string'],
    ['htmlFor',        'for',            'string'],
]);

_lumen_install_reflection(HTMLImageElement.prototype, [
    ['src',            'src',            'url'],
    ['alt',            'alt',            'string'],
    ['srcset',         'srcset',         'string'],
    ['sizes',          'sizes',          'string'],
    ['useMap',         'usemap',         'string'],
    ['isMap',          'ismap',          'bool'],
    ['crossOrigin',    'crossorigin',    'string'],
    ['decoding',       'decoding',       'string'],
    ['loading',        'loading',        'enum',   _LUMEN_LOADING],
    ['referrerPolicy', 'referrerpolicy', 'enum',   _LUMEN_REFERRER_POLICY],
    ['fetchPriority',  'fetchpriority',  'enum',   _LUMEN_FETCH_PRIORITY],
    ['align',          'align',          'string'],
    ['longDesc',       'longdesc',       'url'],
]);

// BUG-630: decoded-image state (HTML LS §4.8.3) — not content-attribute
// reflection, backed by `_lumen_img_state` (nid -> {complete, naturalWidth,
// naturalHeight}), populated by `_lumen_fire_image_load`/`_lumen_fire_image_error`
// once the shell's decode pipeline settles. A node with no entry yet (decode
// still in flight, or never started) reads as the pre-load defaults.
['complete', 'naturalWidth', 'naturalHeight'].forEach(function(prop) {
    Object.defineProperty(HTMLImageElement.prototype, prop, {
        get: function() {
            var n = _lumen_reflect_nid(this);
            var st = (n === -1) ? undefined : _lumen_img_state[n];
            if (!st) return prop === 'complete' ? false : 0;
            return st[prop];
        },
        enumerable: true,
        configurable: true,
    });
});

// BUG-569: `decode()` (HTML LS §4.8.4.4) — settles off the same `_lumen_img_state`
// BUG-630 populates, so it never needs its own decode pipeline: a node already
// `complete` resolves/rejects synchronously (rejects only on the same
// zero-dimensions shape `_lumen_fire_image_error` writes, mirroring how
// `complete`'s getter above already treats that as the failure case); a node
// still in flight waits for the `load`/`error` event `_lumen_fire_image_load`/
// `_lumen_fire_image_error` dispatch once the shell's pipeline settles it.
HTMLImageElement.prototype.decode = function decode() {
    var self = this;
    var n = _lumen_reflect_nid(self);
    return new Promise(function(resolve, reject) {
        function trySettle() {
            var st = (n === -1) ? undefined : _lumen_img_state[n];
            if (!st || !st.complete) { return false; }
            if (st.naturalWidth === 0 && st.naturalHeight === 0) {
                reject(new DOMException('Failed to decode image', 'EncodingError'));
            } else {
                resolve();
            }
            return true;
        }
        // n === -1: not a live element (e.g. called on a detached prototype
        // receiver) — no load/error event will ever come for it.
        if (n === -1) {
            reject(new DOMException('Failed to decode image', 'EncodingError'));
            return;
        }
        if (trySettle()) { return; }
        function onLoad() { cleanup(); trySettle(); }
        function onError() { cleanup(); trySettle(); }
        function cleanup() {
            self.removeEventListener('load', onLoad);
            self.removeEventListener('error', onError);
        }
        self.addEventListener('load', onLoad);
        self.addEventListener('error', onError);
    });
};

// BUG-450: `width`/`height` are not a global attribute pair — until the canvas
// members moved onto `HTMLCanvasElement.prototype` they were served to EVERY
// element by the shared wrapper table, which is why `document.createElement('div')
// .width = 42` wrote a `width` attribute. The interfaces below are the complete
// set HTML LS gives the pair to (checked against `tests/wpt/interfaces/html.idl`),
// and the type differs per interface: `unsigned long` on the four modern ones,
// `DOMString` on the obsolete-but-parsed ones, where `<td width="5">` must read
// back as the string `'5'` and not the number 5. `<canvas>` is deliberately absent
// — its pair resizes a bitmap and is defined next to `getContext`.
[HTMLImageElement.prototype, HTMLVideoElement.prototype,
 HTMLInputElement.prototype, HTMLSourceElement.prototype].forEach(function(_p) {
    _lumen_install_reflection(_p, [
        ['width',      'width',      'ulong', 0],
        ['height',     'height',     'ulong', 0],
    ]);
});
// `<iframe>` is patched per element by `iframe_element.rs` with the same string
// semantics; that own property keeps shadowing this row, which exists for the
// iframes that patch never reaches (`innerHTML`, `createElementNS`).
// (`HTMLMarqueeElement` owns the pair too, per HTML LS, but BUG-605 only
// scoped `loop`/`scrollAmount`/`scrollDelay` -- `width`/`height` on
// `<marquee>` remain unreflected until a future slice asks for them.)
[HTMLIFrameElement.prototype, HTMLEmbedElement.prototype,
 HTMLObjectElement.prototype].forEach(function(_p) {
    _lumen_install_reflection(_p, [
        ['width',      'width',      'string'],
        ['height',     'height',     'string'],
    ]);
});
// BUG-605: `scrollAmount`/`scrollDelay` are ordinary `unsigned long`
// reflections (negative or unparseable falls back to the default), but
// `loop` cannot go through the generic `long` kind -- the spec's parsed
// value must fall back to -1 not just when out of the i32 range but for
// *any* value less than 1 (`loop="-2"` -> -1, confirmed by marquee-loop.html),
// unlike a plain `long` which would let -2 through verbatim.
_lumen_install_reflection(HTMLMarqueeElement.prototype, [
    ['scrollAmount', 'scrollamount', 'ulong', 6],
    ['scrollDelay',  'scrolldelay',  'ulong', 85],
]);
Object.defineProperty(HTMLMarqueeElement.prototype, 'loop', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return -1;
        var p = _lumen_parse_integer(_lumen_u2n(_lumen_get_attr(n, 'loop')));
        if (p === null || p < 1 || p > _LUMEN_LONG_MAX) return -1;
        return p;
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        var p = Number(v);
        p = isFinite(p) ? Math.trunc(p) : 0;
        if (p < _LUMEN_LONG_MIN || p > _LUMEN_LONG_MAX) p = -1;
        _lumen_set_attr(n, 'loop', String(p));
    },
    enumerable: true, configurable: true,
});
_lumen_install_reflection(HTMLTableCellElement.prototype, [
    ['width',          'width',          'string'],
    ['height',         'height',         'string'],
    ['align',          'align',          'string'],
]);
// `width` alone — these three carry no obsolete `height` IDL attribute.
[HTMLTableColElement.prototype, HTMLTableElement.prototype,
 HTMLHRElement.prototype].forEach(function(_p) {
    _lumen_install_reflection(_p, [['width', 'width', 'string']]);
});
// BUG-602: obsolete-but-conforming `align` IDL attribute (HTML LS §obsolete),
// plain string reflection with no keyword restriction. `HTMLTableColElement`
// (`<col>`/`<colgroup>`) is deliberately absent — the living standard gives it
// no `align` reflection, unlike its `width` neighbor above.
[HTMLTableElement.prototype, HTMLHRElement.prototype, HTMLTableCaptionElement.prototype,
 HTMLTableSectionElement.prototype, HTMLTableRowElement.prototype, HTMLDivElement.prototype,
 HTMLHeadingElement.prototype, HTMLLegendElement.prototype,
 HTMLParagraphElement.prototype].forEach(function(_p) {
    _lumen_install_reflection(_p, [['align', 'align', 'string']]);
});
_lumen_install_reflection(HTMLPreElement.prototype, [['width', 'width', 'long', 0]]);

// BUG-607: `HTMLBodyElement`'s five obsolete legacy color IDL attributes
// (HTML LS §obsolete), each `[LegacyNullToEmptyString]` over the body
// element's own `text`/`bgcolor`/`link`/`vlink`/`alink` content attributes.
// `Document.fgColor`/`bgColor`/`linkColor`/`vlinkColor`/`alinkColor` (see the
// `document` object literal) are a thin forward onto these.
_lumen_install_reflection(HTMLBodyElement.prototype, [
    ['text',    'text',    'string-null2empty'],
    ['bgColor', 'bgcolor', 'string-null2empty'],
    ['link',    'link',    'string-null2empty'],
    ['vLink',   'vlink',   'string-null2empty'],
    ['aLink',   'alink',   'string-null2empty'],
]);

_lumen_install_reflection(HTMLScriptElement.prototype, [
    ['src',            'src',            'url-scripturl'],
    ['type',           'type',           'string'],
    ['async',          'async',          'bool'],
    ['defer',          'defer',          'bool'],
    ['noModule',       'nomodule',       'bool'],
    ['crossOrigin',    'crossorigin',    'string'],
    ['integrity',      'integrity',      'string'],
    ['referrerPolicy', 'referrerpolicy', 'enum',   _LUMEN_REFERRER_POLICY],
    ['fetchPriority',  'fetchpriority',  'enum',   _LUMEN_FETCH_PRIORITY],
    // HTML LS §obsolete (BUG-606): legacy IDL attributes reflecting `event`/
    // `for` verbatim as plain strings, no special parsing.
    ['event',          'event',          'string'],
    ['htmlFor',        'for',            'string'],
]);

// HTML LS §4.12.1: IDL `async` — не простая рефлексия: геттер отдаёт true при
// force async (список `_lumen_script_force_async`, mid.js) ИЛИ при атрибуте;
// setter сбрасывает force async в false и лишь потом отражает атрибут —
// `script.async = false` переводит внешний скрипт в «in order» очередь
// (execution-timing/122 «Reinserted script async IDL attribute»).
(function() {
    var proto = HTMLScriptElement.prototype;
    var desc = Object.getOwnPropertyDescriptor(proto, 'async');
    if (!desc || typeof desc.get !== 'function') return;
    Object.defineProperty(proto, 'async', {
        get: function() {
            var nid = this && this.__nid__;
            if (nid !== undefined) {
                var fa = _lumen_script_force_async[nid];
                if (fa === 1) return true;
                // force-async «initially true»: parser-inserted скрипты
                // получают 0 от шелла при prepare-маркировке
                // (`_lumen_script_mark_all_parser_inserted`) и в dw-пути,
                // createElement — 1 с рождения. undefined = ещё не
                // подготовлен (fragment/parse-created) → spec initial true
                // (execution-timing/091, /122).
                if (fa === undefined) return true;
            }
            return desc.get.call(this);
        },
        set: function(v) {
            if (this && this.__nid__ !== undefined) _lumen_script_force_async[this.__nid__] = 0;
            desc.set.call(this, v);
        },
        enumerable: desc.enumerable, configurable: true,
    });
})();

_lumen_install_reflection(HTMLLinkElement.prototype, [
    ['href',           'href',           'url'],
    ['rel',            'rel',            'string'],
    ['media',          'media',          'string'],
    ['hreflang',       'hreflang',       'string'],
    ['type',           'type',           'string'],
    ['as',             'as',             'string'],
    ['sizes',          'sizes',          'string'],
    ['imageSrcset',    'imagesrcset',    'string'],
    ['imageSizes',     'imagesizes',     'string'],
    ['crossOrigin',    'crossorigin',    'string'],
    ['integrity',      'integrity',      'string'],
    ['referrerPolicy', 'referrerpolicy', 'enum',   _LUMEN_REFERRER_POLICY],
    ['fetchPriority',  'fetchpriority',  'enum',   _LUMEN_FETCH_PRIORITY],
]);

// BUG-826: `relList` is the DOMTokenList over the `rel` attribute, and its
// `supports()` is how a page feature-detects a link type — WPT's own
// `preload_helper.js` opens with `link.relList.supports('preload')` and throws
// out of every preload test when the member is missing. Declared per interface
// (not in the shared wrapper table), because the supported-token set differs
// between `<link>` and `<a>` and a shared entry would outrank both (BUG-796).
var _LUMEN_LINK_REL_TOKENS = [
    'alternate', 'canonical', 'author', 'dns-prefetch', 'expect', 'help',
    'icon', 'license', 'manifest', 'modulepreload', 'next', 'pingback',
    'preconnect', 'prefetch', 'preload', 'prev', 'privacy-policy', 'search',
    'stylesheet', 'terms-of-service'
];
var _LUMEN_ANCHOR_REL_TOKENS = [
    'alternate', 'author', 'bookmark', 'external', 'help', 'license', 'next',
    'nofollow', 'noopener', 'noreferrer', 'opener', 'prev', 'privacy-policy',
    'search', 'tag', 'terms-of-service'
];

function _lumen_make_rel_list(nid, supported) {
    var rl = _lumen_make_attr_token_list(nid, 'rel');
    rl.supports = function(token) {
        return supported.indexOf(String(token).toLowerCase()) >= 0;
    };
    return rl;
}
function _lumen_make_link_rel_list(nid) {
    return _lumen_make_rel_list(nid, _LUMEN_LINK_REL_TOKENS);
}
function _lumen_make_anchor_rel_list(nid) {
    return _lumen_make_rel_list(nid, _LUMEN_ANCHOR_REL_TOKENS);
}

// Cached in a wrapper slot exactly like `classList`, so `el.relList === el.relList`
// holds and a token added through one read is visible through the next.
Object.defineProperty(HTMLLinkElement.prototype, 'relList', {
    get: function() {
        if (_lumen_reflect_nid(this) === -1) return null;
        return _lumen_wrapper_slot(this, '__relList__', _lumen_make_link_rel_list);
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLAnchorElement.prototype, 'relList', {
    get: function() {
        if (_lumen_reflect_nid(this) === -1) return null;
        return _lumen_wrapper_slot(this, '__relList__', _lumen_make_anchor_rel_list);
    },
    enumerable: true, configurable: true,
});

// HTML LS §4.6.7 `HTMLLinkElement.disabled` (BUG-1554): the content attribute, plus a script
// verdict. Clearing a present attribute marks the sheet «explicitly enabled» (it then applies even
// as an alternate, whatever `rel` becomes) and starts the load; setting it while the attribute is
// absent and the setter's value is false does nothing.
Object.defineProperty(HTMLLinkElement.prototype, 'disabled', {
    get: function() {
        return _lumen_reflect_nid(this) !== -1 && this.hasAttribute('disabled');
    },
    set: function(v) {
        var nid = _lumen_reflect_nid(this);
        if (nid === -1) return;
        if (v) {
            if (!this.hasAttribute('disabled')) this.setAttribute('disabled', '');
            return;
        }
        if (!this.hasAttribute('disabled')) return;
        this.removeAttribute('disabled');
        _lumen_sheet_set_override(nid, 1);
        delete _lumen_link_sheet_done[nid];
        if (_lumen_resource_is_connected(nid)) {
            _lumen_link_prepare(nid);
        } else if (_lumen_resource_pending[nid] === undefined) {
            // Not in a document yet: the load starts at the next insertion.
            _lumen_resource_pending[nid] = 'link';
            _lumen_resource_pending_count++;
        }
    },
    enumerable: true, configurable: true,
});
// Legacy `HTMLStyleElement.disabled` mirrors `sheet.disabled` (no attribute behind it).
Object.defineProperty(HTMLStyleElement.prototype, 'disabled', {
    get: function() {
        var sheet = this.sheet;
        return sheet ? sheet.disabled : false;
    },
    set: function(v) {
        var nid = _lumen_reflect_nid(this);
        if (nid !== -1) _lumen_sheet_set_override(nid, v ? 2 : 1);
    },
    enumerable: true, configurable: true,
});

_lumen_install_reflection(HTMLStyleElement.prototype, [
    ['media',          'media',          'string'],
    ['type',           'type',           'string'],
]);

// CSSOM §4.3 (CSSOM-1 срез 3): `<style>`/`<link rel=stylesheet>.sheet` — the
// per-element `CSSStyleSheet`, or `null` when this element has no entry in
// the registry (disconnected, or its `<link>` has not loaded / failed — see
// `docs/tasks/p1-cssom-1-stylesheets.md`). BUG-493: the registry is
// reconciled with the DOM on this read, so a `<style>` a script just
// inserted has its sheet at once, as in a browser. One wrapper per sheet:
// CSS-in-JS libraries compare `tag.sheet` by identity across calls.
function _lumen_element_sheet_getter() {
    var nid = _lumen_reflect_nid(this);
    if (nid === -1) return null;
    var idx = _lumen_stylesheet_index_for(nid);
    if (idx === -1) {
        if (this.__lumen_sheet__) this.__lumen_sheet__ = null;
        return null;
    }
    var cached = this.__lumen_sheet__;
    if (cached && cached.ownerNode !== null) return cached;
    var sheet = _lumen_make_css_style_sheet(idx);
    try {
        Object.defineProperty(this, '__lumen_sheet__', { value: sheet, writable: true, configurable: true, enumerable: false });
    } catch (e) { /* frozen wrapper — serve a fresh sheet each time */ }
    return sheet;
}
Object.defineProperty(HTMLStyleElement.prototype, 'sheet', {
    get: _lumen_element_sheet_getter, enumerable: true, configurable: true,
});
Object.defineProperty(HTMLLinkElement.prototype, 'sheet', {
    get: _lumen_element_sheet_getter, enumerable: true, configurable: true,
});

_lumen_install_reflection(HTMLIFrameElement.prototype, [
    ['src',            'src',            'url'],
    ['srcdoc',         'srcdoc',         'html-string'],
    ['name',           'name',           'string'],
    ['allow',          'allow',          'string'],
    ['allowFullscreen','allowfullscreen','bool'],
    ['loading',        'loading',        'enum',   _LUMEN_LOADING],
    ['referrerPolicy', 'referrerpolicy', 'enum',   _LUMEN_REFERRER_POLICY],
    ['fetchPriority',  'fetchpriority',  'enum',   _LUMEN_FETCH_PRIORITY],
    ['align',          'align',          'string'],
    ['longDesc',       'longdesc',       'url'],
]);

// BUG-854 — HTML LS §16.3.3 `HTMLFrameElement`. Obsolete, still parsed, and a
// real nested browsing context host: WPT's own `name-attribute.window.js` opens
// with «frame — this works without <frameset>, so great», i.e. the element is
// loaded wherever it stands, not only inside a frameset.
_lumen_install_reflection(HTMLFrameElement.prototype, [
    ['src',          'src',          'url'],
    ['name',         'name',         'string'],
    ['scrolling',    'scrolling',    'string'],
    ['frameBorder',  'frameborder',  'string'],
    ['longDesc',     'longdesc',     'url'],
    ['noResize',     'noresize',     'bool'],
    ['marginHeight', 'marginheight', 'string'],
    ['marginWidth',  'marginwidth',  'string'],
]);
// `contentDocument`/`contentWindow` read the same sub-document registry as
// `<iframe>` (BUG-480 срез 2, `frame_bridge.rs`) — the shell registers a
// binding per host node id regardless of the host's tag. Installed on the
// **prototype**, unlike `iframe_element.rs`'s per-element patch: a `<frame>`
// written by the parser never passes through a `createElement` hook, and the
// prototype covers both origins with one definition. `typeof`-guard keeps the
// shim working in runtimes installed without the bridge (`--dump-*`, SVG
// rasterization, unit tests).
_lumen_frame_define_content_accessors(HTMLFrameElement.prototype);
function _lumen_frame_define_content_accessors(proto) {
    Object.defineProperty(proto, 'contentDocument', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            return (typeof _lumen_frame_content_document === 'function' && n !== -1)
                ? _lumen_frame_content_document(n)
                : null;
        },
        enumerable: true,
        configurable: true,
    });
    Object.defineProperty(proto, 'contentWindow', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            return (typeof _lumen_frame_content_window === 'function' && n !== -1)
                ? _lumen_frame_content_window(n)
                : null;
        },
        enumerable: true,
        configurable: true,
    });
}

// `scheme` is the obsolete-but-conforming member (HTML LS §16.3); `charset` is a
// content attribute with NO IDL counterpart on this interface — checked against
// `tests/wpt/interfaces/html.idl`, which BUG-796 got backwards.
_lumen_install_reflection(HTMLMetaElement.prototype, [
    ['name',           'name',           'string'],
    ['content',        'content',        'string'],
    ['httpEquiv',      'http-equiv',     'string'],
    ['media',          'media',          'string'],
    ['scheme',         'scheme',         'string'],
]);

_lumen_install_reflection(HTMLTableCellElement.prototype, [
    ['colSpan',        'colspan',        'ulong',  1],
    ['rowSpan',        'rowspan',        'ulong',  1],
    ['headers',        'headers',        'string'],
    ['abbr',           'abbr',           'string'],
    ['scope',          'scope',          'string'],
]);

_lumen_install_reflection(HTMLTableColElement.prototype, [
    ['span',           'span',           'ulong',  1],
]);

_lumen_install_reflection(HTMLOListElement.prototype, [
    ['reversed',       'reversed',       'bool'],
    ['start',          'start',          'long',   1],
    ['type',           'type',           'string'],
]);

// HTML LS §4.4.8: `value` is a plain `long` reflection (default 0), `type` a string. The marker
// number itself lives in layout (BUG-1547); the IDL getter does not expose it.
_lumen_install_reflection(HTMLLIElement.prototype, [
    ['value',          'value',          'long',   0],
    ['type',           'type',           'string'],
]);

_lumen_install_reflection(HTMLTimeElement.prototype, [
    ['dateTime',       'datetime',       'string'],
]);

_lumen_install_reflection(HTMLQuoteElement.prototype, [
    ['cite',           'cite',           'url'],
]);

_lumen_install_reflection(HTMLModElement.prototype, [
    ['cite',           'cite',           'url'],
    ['dateTime',       'datetime',       'string'],
]);

_lumen_install_reflection(HTMLTrackElement.prototype, [
    ['kind',           'kind',           'enum',   { def: 'subtitles', keys: [
        'subtitles', 'captions', 'descriptions', 'chapters', 'metadata'] }],
    ['src',            'src',            'url'],
    ['srclang',        'srclang',        'string'],
    ['label',          'label',          'string'],
    ['default',        'default',        'bool'],
]);

_lumen_install_reflection(HTMLSourceElement.prototype, [
    ['src',            'src',            'url'],
    ['type',           'type',           'string'],
    ['srcset',         'srcset',         'string'],
    ['sizes',          'sizes',          'string'],
    ['media',          'media',          'string'],
]);

// <video>/<audio> share HTMLMediaElement's attributes; Lumen has no
// HTMLMediaElement interface yet, so the rows are installed on both. <audio>
// additionally carries its own `src` accessor (`audio_element.rs`) that drives
// the media loader — an own property, so it keeps shadowing the row below.
[HTMLVideoElement.prototype, HTMLAudioElement.prototype].forEach(function(_p) {
    _lumen_install_reflection(_p, [
        ['src',          'src',          'url'],
        ['preload',      'preload',      'string'],
        ['crossOrigin',  'crossorigin',  'string'],
        ['autoplay',     'autoplay',     'bool'],
        ['loop',         'loop',         'bool'],
        ['controls',     'controls',     'bool'],
        ['defaultMuted', 'muted',        'bool'],
        ['playsInline',  'playsinline',  'bool'],
        // BUG-925: fallback for a wrapper `audio_element.rs`/`video_element.js`
        // has not patched yet — both shadow this with an own `loading`
        // accessor once patched, needed to resume a deferred lazy load.
        ['loading',      'loading',      'enum',   _LUMEN_LOADING],
    ]);
});
_lumen_install_reflection(HTMLVideoElement.prototype, [
    ['poster',         'poster',         'url'],
]);

_lumen_install_reflection(HTMLObjectElement.prototype, [
    ['type',           'type',           'string'],
    ['name',           'name',           'string'],
    ['useMap',         'usemap',         'string'],
]);

_lumen_install_reflection(HTMLEmbedElement.prototype, [
    ['type',           'type',           'string'],
]);

// OBJECT-1 срез 3: доступ к вложенному документу `<object>` — тот же бридж
// под-документов, что у `<iframe>` (`frame_bridge.rs`): shell регистрирует
// биндинг «хост → под-документ» в `spawn_frame` для `<object>`/`<embed>` так же,
// как для `<iframe>`. Без биндинга (ресурс — картинка или fallback, загрузка не
// удалась, фрейм ещё не загружен) — null; cross-origin — null у
// `contentDocument`, но не у `contentWindow` (HTML LS §4.8.7, §4.8.5).
// `<embed>` по IDL имеет только `getSVGDocument()`.
Object.defineProperty(HTMLObjectElement.prototype, 'contentDocument', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return (n === -1 || typeof _lumen_frame_content_document !== 'function')
            ? null : _lumen_frame_content_document(n);
    },
    configurable: true, enumerable: true,
});
Object.defineProperty(HTMLObjectElement.prototype, 'contentWindow', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return (n === -1 || typeof _lumen_frame_content_window !== 'function')
            ? null : _lumen_frame_content_window(n);
    },
    configurable: true, enumerable: true,
});
// `getSVGDocument()` отдаёт вложенный документ, только если он построен как
// SVG (`image/svg+xml`, HTML LS §4.8.7). OBJECT-1 срез 5: shell строит такой
// документ для SVG-ответа `<object>`/`<embed>` (рисует его по-прежнему resvg).
[HTMLObjectElement.prototype, HTMLEmbedElement.prototype].forEach(function(p) {
    Object.defineProperty(p, 'getSVGDocument', {
        value: function getSVGDocument() {
            var n = _lumen_reflect_nid(this);
            var d = (n === -1 || typeof _lumen_frame_content_document !== 'function')
                ? null : _lumen_frame_content_document(n);
            return (d && d.contentType === 'image/svg+xml') ? d : null;
        },
        writable: true, configurable: true, enumerable: true,
    });
});

// BUG-798: `object.data`/`embed.src` are plain URL-reflecting attributes like
// any other, but setting either while the element is connected must also
// (re)start the resource load (`object-events.html`, `embed-change-src.html`)
// — a plain `_lumen_install_reflection('url')` row never notifies anything.
[['HTMLObjectElement', 'data', 'object'], ['HTMLEmbedElement', 'src', 'embed']]
    .forEach(function(row) {
        var proto = globalThis[row[0]].prototype;
        var attr = row[1], tag = row[2];
        Object.defineProperty(proto, attr, {
            get: function() {
                var n = _lumen_reflect_nid(this);
                return n === -1 ? '' : _lumen_reflect_url(n, attr);
            },
            set: function(v) {
                var n = _lumen_reflect_nid(this);
                if (n === -1) return;
                _lumen_set_attr(n, attr, String(v));
                _lumen_embed_object_attr_changed(n, tag, attr);
            },
            enumerable: true, configurable: true
        });
    });

_lumen_install_reflection(HTMLMapElement.prototype,     [['name', 'name', 'string']]);
_lumen_install_reflection(HTMLSlotElement.prototype,    [['name', 'name', 'string']]);
_lumen_install_reflection(HTMLDetailsElement.prototype, [['name', 'name', 'string']]);

// HTML LS §4.2.3: `base.href` resolves against the *document* URL, never against
// the base URL it is itself defining — so it cannot be an ordinary `url` row.
Object.defineProperty(HTMLBaseElement.prototype, 'href', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        var docUrl = '';
        try {
            if (typeof location !== 'undefined' && location.href) docUrl = String(location.href);
        } catch (e) {}
        if (n === -1) return docUrl;
        var v = _lumen_u2n(_lumen_get_attr(n, 'href'));
        if (v === null || String(v) === '') return docUrl;
        return _url_resolve_doc(String(v), docUrl);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n !== -1) _lumen_set_attr(n, 'href', String(v));
    },
    enumerable: true, configurable: true,
});
_lumen_install_reflection(HTMLBaseElement.prototype, [['target', 'target', 'string']]);

// `text` is a child-text alias rather than an attribute reflection, so it is
// defined by hand: HTML LS §4.5.1 (`a.text`), §4.12.1 (`script.text`).
// TRUSTEDTYPES-1 срез 4: `HTMLScriptElement.text` is the third member of the
// TT §4.4 property-type table's script trio (with `.textContent`/`.innerText`
// above) — `HTMLAnchorElement.text` is a plain string alias sharing this same
// definition and must stay untouched, hence the per-element interface check
// rather than gating the whole `forEach` on the sink.
[HTMLAnchorElement.prototype, HTMLScriptElement.prototype].forEach(function(_p) {
    var _isScriptText = _p === HTMLScriptElement.prototype;
    Object.defineProperty(_p, 'text', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            return n === -1 ? '' : _lumen_get_text_content(n);
        },
        set: function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            var s = (_isScriptText && typeof _lumen_tt_get_compliant_script === 'function')
                ? _lumen_tt_get_compliant_script(v, 'HTMLScriptElement text')
                : String(v);
            _lumen_set_text_content(n, s);
        },
        enumerable: true, configurable: true,
    });
});

// `type` is fixed for these two interfaces (HTML LS §4.10.7/§4.10.11) — they
// have no `type` content attribute at all, so it is a read-only getter.
Object.defineProperty(HTMLTextAreaElement.prototype, 'type', {
    get: function() { return 'textarea'; }, enumerable: true, configurable: true,
});
Object.defineProperty(HTMLSelectElement.prototype, 'type', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return (n !== -1 && _lumen_has_attr(n, 'multiple')) ? 'select-multiple' : 'select-one';
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLFieldSetElement.prototype, 'type', {
    get: function() { return 'fieldset'; }, enumerable: true, configurable: true,
});

// HTML LS §4.10.7: `showPicker()` opens the select's dropdown — the same
// native picker a click opens, so `:open` matches while it is up. Queued to
// the shell via `_lumen_request_picker`, drained in `about_to_wait`.
HTMLSelectElement.prototype.showPicker = function() {
    var nid = _lumen_reflect_nid(this);
    if (nid === -1) return;
    if (this.disabled) {
        var err = new Error('showPicker() called on a disabled element');
        err.name = 'InvalidStateError';
        throw err;
    }
    // Same contract as the input version: `:open` is synchronous, the shell
    // request only opens the dropdown UI.
    if (typeof _lumen_request_picker === 'function') {
        this.setAttribute('data-lumen-select-open', '');
        _lumen_request_picker(nid);
    }
};

// HTML LS §4.12.3 — `readonly attribute DocumentFragment content`, an IDL
// attribute of HTMLTemplateElement and of nothing else. It used to be declared in
// `_LUMEN_WRAPPER_MEMBERS`, i.e. on the shared wrapper prototype every element
// gets, where its «not a template → undefined» branch shadowed the reflected
// `HTMLMetaElement.content` (and would shadow any future `content` on another
// interface) — BUG-796. `testharness.js` reads `meta.content` to pick its own
// timeout, so that shadow cost every `<meta name=timeout content=long>` test the
// long ceiling. Placed here, only a `<template>` wrapper can reach it, because
// `_lumen_element_prototype_for` hands out this prototype for the TEMPLATE tag
// alone.
Object.defineProperty(HTMLTemplateElement.prototype, 'content', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        // `[SameObject]`: the fragment NODE has been stable since BUG-368 (the
        // native side creates it once and remembers it, `createElement`-built
        // templates included), but `_lumen_make_document_fragment` mints a fresh
        // literal per call, so `t.content !== t.content` held and an expando
        // written on the fragment was lost. The wrapper is cached on the element
        // wrapper, which is itself interned per nid (BUG-291).
        var cached = this.__templateContent__;
        if (cached !== undefined) return cached;
        var frag_nid = _lumen_u2n(_lumen_get_template_content(n));
        if (frag_nid === null) return null;
        var frag = _lumen_make_document_fragment(frag_nid);
        _lumen_wrapper_set_slot(this, '__templateContent__', frag);
        return frag;
    },
    enumerable: true, configurable: true,
});

// ── Form-control associations, collections and activation (BUG-383) ──────────
// Everything below is the non-reflection half of the same gap: `form.elements`
// was a plain `Array` (so `namedItem`/named access silently did nothing),
// `select.options`/`selectedIndex` did not exist, and no element had `click()`,
// `select()` or `setSelectionRange()` — the standard ways to drive a form from
// script and the ones every polyfill and e2e helper reaches for first.

// Tags that are «listed elements» for the purposes of `form.elements`
// (HTML LS §4.10.3). `<option>` is deliberately absent: it belongs to
// `select.options`, not to the form's control list.
var _LUMEN_LISTED_TAGS = {
    INPUT: 1, SELECT: 1, TEXTAREA: 1, BUTTON: 1, FIELDSET: 1, OBJECT: 1, OUTPUT: 1,
};
// Controls a <label> can label (HTML LS §4.10.4 «labelable elements»).
var _LUMEN_LABELABLE_TAGS = {
    INPUT: 1, SELECT: 1, TEXTAREA: 1, BUTTON: 1, METER: 1, OUTPUT: 1, PROGRESS: 1,
};
// `<input>` types with a text-entry cursor, i.e. the ones whose selection API
// is defined (HTML LS §4.10.5.4). Everything else answers `null`.
var _LUMEN_SELECTABLE_INPUT_TYPES = {
    text: 1, search: 1, url: 1, tel: 1, password: 1,
};

// nid → true/false override of an <option>'s selectedness, set by
// `option.selected = …` / `select.selectedIndex = …`. Absent means «follow the
// `selected` content attribute», which is the markup default.
var _lumen_option_selected = {};
// nid → true while an activation behaviour is running on that node, so a
// `click()` inside a click handler for the same element cannot recurse forever
// (label → control → label is the usual cycle).
var _lumen_click_in_progress = {};

// Depth-first element descendants of `nid`, in tree order.
function _lumen_descendant_elements(nid, out) {
    var kids = _lumen_get_children(nid);
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_text_node(kids[i]) || _lumen_is_comment_node(kids[i]) || _lumen_is_processing_instruction_node(kids[i])) continue;
        out.push(kids[i]);
        _lumen_descendant_elements(kids[i], out);
    }
    return out;
}

// HTML LS §4.10.18.6 «form owner»: the form named by the control's `form`
// content attribute, else the nearest ancestor <form>.
function _lumen_form_owner(nid) {
    var formId = _lumen_u2n(_lumen_get_attr(nid, 'form'));
    if (formId !== null && String(formId) !== '') {
        var byId = _lumen_u2n(_lumen_get_element_by_id(String(formId)));
        if (byId !== null && (_lumen_get_tag_name(byId) || '').toUpperCase() === 'FORM') return byId;
        return -1;
    }
    var cur = _lumen_u2n(_lumen_get_parent(nid));
    for (var guard = 0; guard < 512 && cur !== null; guard++) {
        if ((_lumen_get_tag_name(cur) || '').toUpperCase() === 'FORM') return cur;
        cur = _lumen_u2n(_lumen_get_parent(cur));
    }
    return -1;
}

// The controls a <form> or <fieldset> owns, in tree order.
function _lumen_listed_controls(owner_nid) {
    var all = _lumen_descendant_elements(owner_nid, []);
    var out = [];
    var ownerIsForm = (_lumen_get_tag_name(owner_nid) || '').toUpperCase() === 'FORM';
    for (var i = 0; i < all.length; i++) {
        var tag = (_lumen_get_tag_name(all[i]) || '').toUpperCase();
        if (_LUMEN_LISTED_TAGS[tag] !== 1) continue;
        // A control inside the subtree but re-parented by a `form` attribute
        // belongs to that other form, not to this one.
        if (ownerIsForm && _lumen_form_owner(all[i]) !== owner_nid) continue;
        out.push(all[i]);
    }
    return out;
}

// HTML LS §4.10.3 named getter backing (`form.text`, `form.elements`-style
// access on the <form> itself): the listed controls whose `name` or `id`
// equals `name`. One match → the element; several → a collection (the spec's
// RadioNodeList case collapses to a plain HTMLCollection here — no interface
// of its own is defined).
function _lumen_form_named_control(form_nid, name) {
    var matches = null;
    var controls = _lumen_listed_controls(form_nid);
    for (var i = 0; i < controls.length; i++) {
        var c = controls[i];
        var nm = _lumen_u2n(_lumen_get_attr(c, 'name'));
        var id = _lumen_u2n(_lumen_get_attr(c, 'id'));
        if ((nm !== null && String(nm) === name) || (id !== null && String(id) === name)) {
            (matches || (matches = [])).push(c);
        }
    }
    if (matches === null) return null;
    if (matches.length === 1) return _lumen_make_element(matches[0]);
    return _lumen_make_nid_collection(function() { return matches; }, HTMLCollection.prototype);
}

// HTML LS §4.10.3 — `HTMLFormControlsCollection`, the interface `form.elements`
// is supposed to return. It was a plain `Array` before, which silently lacked
// `namedItem()` and named access while `Array` methods made it look complete.
function HTMLFormControlsCollection() { throw new TypeError('Illegal constructor'); }
HTMLFormControlsCollection.prototype = Object.create(HTMLCollection.prototype);
HTMLFormControlsCollection.prototype.constructor = HTMLFormControlsCollection;
window.HTMLFormControlsCollection = HTMLFormControlsCollection;

// HTML LS §4.10.7 — `HTMLOptionsCollection`, returned by `select.options`.
function HTMLOptionsCollection() { throw new TypeError('Illegal constructor'); }
HTMLOptionsCollection.prototype = Object.create(HTMLCollection.prototype);
HTMLOptionsCollection.prototype.constructor = HTMLOptionsCollection;
window.HTMLOptionsCollection = HTMLOptionsCollection;

// `for (var c of form.elements)` / `[...select.options]` — the indexed getter
// alone does not make a legacy platform object iterable. `Symbol.toStringTag`
// goes on at the same time so `Object.prototype.toString.call(...)` names the
// interface instead of answering the `[object Object]` that made the old
// `Array` masquerade so hard to spot.
[['HTMLCollection', HTMLCollection.prototype],
 // BUG-412: `getElementsByName` hands out a NodeList, so `[...list]` and
 // `Object.prototype.toString.call(list)` must work on it too.
 ['NodeList', NodeList.prototype],
 ['HTMLFormControlsCollection', HTMLFormControlsCollection.prototype],
 ['HTMLOptionsCollection', HTMLOptionsCollection.prototype],
 // NamedNodeMap (BUG-732) is indexed the same way, so `[...el.attributes]`
 // and `for (var a of el.attributes)` come from the same iterator.
 ['NamedNodeMap', NamedNodeMap.prototype]].forEach(function(_e) {
    if (typeof Symbol === 'undefined' || !Symbol.iterator) return;
    var _p = _e[1];
    if (!_p[Symbol.iterator]) {
        Object.defineProperty(_p, Symbol.iterator, {
            value: function() {
                var self = this, i = 0;
                return { next: function() {
                    return i < self.length ? { value: self[i++], done: false }
                                           : { value: undefined, done: true };
                } };
            },
            writable: true, configurable: true, enumerable: false,
        });
    }
    if (Symbol.toStringTag) {
        Object.defineProperty(_p, Symbol.toStringTag, {
            value: _e[0], writable: false, configurable: true, enumerable: false,
        });
    }
});

[HTMLFormElement.prototype, HTMLFieldSetElement.prototype].forEach(function(_p) {
    Object.defineProperty(_p, 'elements', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return _lumen_make_nid_collection(function() { return []; },
                                                            HTMLFormControlsCollection.prototype);
            return _lumen_make_nid_collection(function() { return _lumen_listed_controls(n); },
                                              HTMLFormControlsCollection.prototype);
        },
        enumerable: true, configurable: true,
    });
});
Object.defineProperty(HTMLFormElement.prototype, 'length', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return n === -1 ? 0 : _lumen_listed_controls(n).length;
    },
    enumerable: true, configurable: true,
});

// Form-owner back-references on the controls themselves (HTML LS §4.10.18.6).
['HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement', 'HTMLButtonElement',
 'HTMLFieldSetElement', 'HTMLObjectElement', 'HTMLOutputElement', 'HTMLLabelElement',
 'HTMLLegendElement'].forEach(function(_iface) {
    Object.defineProperty(globalThis[_iface].prototype, 'form', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return null;
            var f = _lumen_form_owner(n);
            return f === -1 ? null : _lumen_make_element(f);
        },
        enumerable: true, configurable: true,
    });
});
// `<option>.form` is the form of its owning <select>, not its own ancestor form.
Object.defineProperty(HTMLOptionElement.prototype, 'form', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var sel = _lumen_option_owner_select(n);
        if (sel === -1) return null;
        var f = _lumen_form_owner(sel);
        return f === -1 ? null : _lumen_make_element(f);
    },
    enumerable: true, configurable: true,
});

// HTML LS §4.10.4 — the <label>s associated with a control: every ancestor
// <label>, plus every `<label for=id>` pointing at it.
function _lumen_labels_for(nid) {
    var out = [];
    var id = _lumen_u2n(_lumen_get_attr(nid, 'id'));
    var cur = _lumen_u2n(_lumen_get_parent(nid));
    for (var guard = 0; guard < 512 && cur !== null; guard++) {
        if ((_lumen_get_tag_name(cur) || '').toUpperCase() === 'LABEL') out.push(cur);
        cur = _lumen_u2n(_lumen_get_parent(cur));
    }
    if (id !== null && String(id) !== '') {
        var all = _lumen_descendant_elements(_lumen_root_nid, []);
        for (var i = 0; i < all.length; i++) {
            if ((_lumen_get_tag_name(all[i]) || '').toUpperCase() !== 'LABEL') continue;
            if (_lumen_u2n(_lumen_get_attr(all[i], 'for')) === String(id)) {
                if (out.indexOf(all[i]) === -1) out.push(all[i]);
            }
        }
    }
    return out;
}
['HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement', 'HTMLButtonElement',
 'HTMLOutputElement', 'HTMLProgressElement', 'HTMLMeterElement'].forEach(function(_iface) {
    Object.defineProperty(globalThis[_iface].prototype, 'labels', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return null;
            return _lumen_make_nid_collection(function() { return _lumen_labels_for(n); },
                                              HTMLCollection.prototype);
        },
        enumerable: true, configurable: true,
    });
});

// HTML LS §4.10.4 — a <label>'s associated control: the element named by
// `for`, else the first labelable descendant. Returns -1 if neither
// resolves. Shared by `label.control` below and the focus-forwarding branch
// of `HTMLElement.prototype.focus`/`_lumen_is_focusable` (BUG-951).
function _lumen_label_control_nid(nid) {
    var target = _lumen_u2n(_lumen_get_attr(nid, 'for'));
    if (target !== null && String(target) !== '') {
        var byId = _lumen_u2n(_lumen_get_element_by_id(String(target)));
        if (byId === null) return -1;
        var t = (_lumen_get_tag_name(byId) || '').toUpperCase();
        return _LUMEN_LABELABLE_TAGS[t] === 1 ? byId : -1;
    }
    var desc = _lumen_descendant_elements(nid, []);
    for (var i = 0; i < desc.length; i++) {
        if (_LUMEN_LABELABLE_TAGS[(_lumen_get_tag_name(desc[i]) || '').toUpperCase()] === 1) {
            return desc[i];
        }
    }
    return -1;
}

// HTML LS §4.10.4 — `label.control`: the element named by `for`, else the first
// labelable descendant.
Object.defineProperty(HTMLLabelElement.prototype, 'control', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var ctrl = _lumen_label_control_nid(n);
        return ctrl === -1 ? null : _lumen_make_element(ctrl);
    },
    enumerable: true, configurable: true,
});

// ── <select> / <option> (HTML LS §4.10.7, §4.10.10) ──────────────────────────

// The flattened list of options of a <select>: direct <option> children plus
// the ones nested in <optgroup>.
function _lumen_select_options(select_nid) {
    var out = [];
    var kids = _lumen_get_children(select_nid);
    for (var i = 0; i < kids.length; i++) {
        var tag = (_lumen_get_tag_name(kids[i]) || '').toUpperCase();
        if (tag === 'OPTION') out.push(kids[i]);
        else if (tag === 'OPTGROUP') {
            var sub = _lumen_get_children(kids[i]);
            for (var j = 0; j < sub.length; j++) {
                if ((_lumen_get_tag_name(sub[j]) || '').toUpperCase() === 'OPTION') out.push(sub[j]);
            }
        }
    }
    return out;
}
// HTML LS §4.10.7: the `length` setting algorithm shared by
// `HTMLSelectElement.length` and `HTMLOptionsCollection.length` (BUG-609) --
// out-of-range `v` (not `0 <= v <= 100000`) is silently ignored; in range,
// shrinking removes trailing options and growing appends bare `<option>`s.
function _lumen_options_set_length(select_nid, v) {
    var want = Number(v);
    if (!isFinite(want) || want < 0 || want > 100000) return;
    want = Math.trunc(want);
    var opts = _lumen_select_options(select_nid);
    if (want < opts.length) {
        for (var i = opts.length - 1; i >= want; i--) _lumen_make_element(opts[i]).remove();
    } else if (want > opts.length) {
        var sel = _lumen_make_element(select_nid);
        for (var j = opts.length; j < want; j++) sel.appendChild(new Option());
    }
}
function _lumen_option_owner_select(option_nid) {
    var cur = _lumen_u2n(_lumen_get_parent(option_nid));
    for (var guard = 0; guard < 8 && cur !== null; guard++) {
        var tag = (_lumen_get_tag_name(cur) || '').toUpperCase();
        if (tag === 'SELECT') return cur;
        if (tag !== 'OPTGROUP') return -1;
        cur = _lumen_u2n(_lumen_get_parent(cur));
    }
    return -1;
}
function _lumen_option_text(nid) {
    var t = _lumen_get_text_content(nid);
    return (t === null || t === undefined) ? '' : String(t).trim();
}
function _lumen_option_is_selected(option_nid) {
    if (_lumen_option_selected[option_nid] !== undefined) return _lumen_option_selected[option_nid];
    return _lumen_has_attr(option_nid, 'selected');
}
// HTML LS §4.10.7 «ask for a reset»: a single-selection <select> always has a
// selected option — the first non-disabled one when the markup names none.
function _lumen_select_selected_index(select_nid) {
    var opts = _lumen_select_options(select_nid);
    for (var i = 0; i < opts.length; i++) if (_lumen_option_is_selected(opts[i])) return i;
    if (!_lumen_has_attr(select_nid, 'multiple')) {
        for (var j = 0; j < opts.length; j++) {
            if (!_lumen_has_attr(opts[j], 'disabled')) return j;
        }
    }
    return -1;
}
function _lumen_select_set_index(select_nid, index) {
    var opts = _lumen_select_options(select_nid);
    for (var i = 0; i < opts.length; i++) _lumen_option_selected[opts[i]] = (i === index);
    // The shell's own copy of the value is now stale; recompute on next read.
    delete _input_values[select_nid];
}
function _lumen_select_set_value(select_nid, value) {
    var opts = _lumen_select_options(select_nid);
    var match = -1;
    for (var i = 0; i < opts.length; i++) {
        if (_lumen_make_element(opts[i]).value === value) { match = i; break; }
    }
    _lumen_select_set_index(select_nid, match);
    if (match === -1) _input_values[select_nid] = '';
}
// HTML LS §4.10.7 «selectedness» via keyboard: ArrowUp/ArrowDown on a closed
// single-selection <select> move the selection and commit it at once —
// `input` + `change` fire immediately (text fields defer `change` to blur).
function _lumen_select_key_move(select_nid, dir) {
    var opts = _lumen_select_options(select_nid);
    if (opts.length === 0) return;
    var i = _lumen_select_selected_index(select_nid);
    for (var guard = 0; guard < opts.length; guard++) {
        i += dir;
        if (i < 0 || i >= opts.length) break;
        if (_lumen_has_attr(opts[i], 'disabled')) continue;
        _lumen_select_set_index(select_nid, i);
        _lumen_dispatch_rich(select_nid, new Event('input',  { bubbles: true, cancelable: false, composed: true }));
        _lumen_dispatch_rich(select_nid, new Event('change', { bubbles: true, cancelable: false, composed: false }));
        return;
    }
}

Object.defineProperty(HTMLSelectElement.prototype, 'options', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        return _lumen_make_nid_collection(function() { return _lumen_select_options(n); },
                                          HTMLOptionsCollection.prototype, undefined, undefined, n,
                                          function(v) { _lumen_options_set_length(n, v); });
    },
    enumerable: true, configurable: true,
});
// HTML LS §4.10.7: `add(element, before)` also lives on `HTMLOptionsCollection`
// (BUG-576) as a mirror of `HTMLSelectElement.prototype.add` below — the
// owning <select>'s nid was stashed on the collection by the getter above.
HTMLOptionsCollection.prototype.add = function(element, before) {
    var sel = this[_LUMEN_COLLECTION_OWNER_NID];
    if (sel === undefined || sel === -1) return;
    HTMLSelectElement.prototype.add.call(_lumen_make_element(sel), element, before);
};
Object.defineProperty(HTMLSelectElement.prototype, 'selectedOptions', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        return _lumen_make_nid_collection(function() {
            return _lumen_select_options(n).filter(_lumen_option_is_selected);
        }, HTMLCollection.prototype);
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLSelectElement.prototype, 'length', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return n === -1 ? 0 : _lumen_select_options(n).length;
    },
    set: function(v) {
        // HTML LS: `select.length = N` runs the same length-setting algorithm
        // as `select.options.length = N` (BUG-609).
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        _lumen_options_set_length(n, v);
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLSelectElement.prototype, 'selectedIndex', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return -1;
        // A shell-driven pick lands in `_input_values`; map it back to an index
        // so `selectedIndex` and `value` cannot disagree.
        if (_input_values[n] !== undefined) {
            var opts = _lumen_select_options(n);
            for (var i = 0; i < opts.length; i++) {
                if (_lumen_make_element(opts[i]).value === _input_values[n]) return i;
            }
            return -1;
        }
        return _lumen_select_selected_index(n);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        var idx = Number(v); if (!isFinite(idx)) idx = -1;
        _lumen_select_set_index(n, Math.trunc(idx));
    },
    enumerable: true, configurable: true,
});
HTMLSelectElement.prototype.item = function(i) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return null;
    var opts = _lumen_select_options(n);
    i = i >>> 0;
    return i < opts.length ? _lumen_make_element(opts[i]) : null;
};
HTMLSelectElement.prototype.namedItem = function(name) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return null;
    return _lumen_html_collection_named(_lumen_select_options(n), String(name));
};
// HTML LS §4.10.7: `add(element, before)` — `before` is an option or an index;
// omitted/null appends.
HTMLSelectElement.prototype.add = function(element, before) {
    var n = _lumen_reflect_nid(this);
    if (n === -1 || !element) return;
    if (before === undefined || before === null) { this.appendChild(element); return; }
    var refNid = -1;
    if (typeof before === 'number') {
        var opts = _lumen_select_options(n);
        var bi = Math.trunc(before);
        if (bi >= 0 && bi < opts.length) refNid = opts[bi];
    } else if (before.__nid__ !== undefined) {
        refNid = before.__nid__;
    }
    if (refNid === -1) { this.appendChild(element); return; }
    var parent = _lumen_u2n(_lumen_get_parent(refNid));
    if (parent === null) { this.appendChild(element); return; }
    _lumen_make_element(parent).insertBefore(element, _lumen_make_element(refNid));
};
// `select.remove(index)` (HTML LS §4.10.7) lives in the wrapper's own `remove`,
// next to `ChildNode.remove()` — an own property shadows the prototype, so an
// override here would never run.

Object.defineProperty(HTMLOptionElement.prototype, 'selected', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return n === -1 ? false : _lumen_option_is_selected(n);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        var sel = _lumen_option_owner_select(n);
        if (v && sel !== -1 && !_lumen_has_attr(sel, 'multiple')) {
            var opts = _lumen_select_options(sel);
            for (var i = 0; i < opts.length; i++) _lumen_option_selected[opts[i]] = (opts[i] === n);
        } else {
            _lumen_option_selected[n] = !!v;
        }
        if (sel !== -1) delete _input_values[sel];
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLOptionElement.prototype, 'index', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return 0;
        var sel = _lumen_option_owner_select(n);
        if (sel === -1) return 0;
        var idx = _lumen_select_options(sel).indexOf(n);
        return idx === -1 ? 0 : idx;
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLOptionElement.prototype, 'text', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return n === -1 ? '' : _lumen_option_text(n);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n !== -1) _lumen_set_text_content(n, String(v));
    },
    enumerable: true, configurable: true,
});
// `label` reflects the content attribute but falls back to the option's text.
Object.defineProperty(HTMLOptionElement.prototype, 'label', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return '';
        var v = _lumen_u2n(_lumen_get_attr(n, 'label'));
        return v !== null ? String(v) : _lumen_option_text(n);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n !== -1) _lumen_set_attr(n, 'label', String(v));
    },
    enumerable: true, configurable: true,
});
// HTML LS §4.10.10 — the legacy `Option(text, value, defaultSelected, selected)`
// factory, the counterpart of `Image()`.
_lumen_define_legacy_factory('Option', HTMLOptionElement.prototype, function(text, value, defaultSelected, selected) {
    var op = document.createElement('option');
    if (text !== undefined && text !== null && String(text) !== '') op.text = String(text);
    if (value !== undefined && value !== null) op.setAttribute('value', String(value));
    if (defaultSelected) op.setAttribute('selected', '');
    op.selected = !!selected;
    return op;
});

// ── <table>/<tr>/<thead>/<tbody>/<tfoot> (HTML LS §4.9.11, BUG-581) ──────────
// The four table interfaces (`HTMLTableElement`, `HTMLTableSectionElement` —
// shared by thead/tbody/tfoot, `HTMLTableRowElement`, `HTMLTableCellElement`)
// plus `HTMLTableCaptionElement` were generated as bare non-constructible
// stubs (`web_api_shim_mid.js`'s interface loop) with zero table-specific
// members. Every helper below is namespace- and tag-aware because the tests
// deliberately plant foreign-namespace/`createElementNS` lookalikes (a `<tr>`
// in namespace "foo" must not count as a row) — `_lumen_get_tag_name` upper-
// cases regardless of namespace (BUG-322), so a bare tag compare is not
// enough; `_lumen_is_html_tag` folds in the `_lumen_is_html_namespace` check
// already used by `_lumen_html_collection_named` above.
function _lumen_is_html_tag(nid, tag) {
    return _lumen_is_html_namespace(nid) && (_lumen_get_tag_name(nid) || '').toUpperCase() === tag;
}
// Row group used by both `HTMLTableElement.rows` (sandwiched between thead's
// and tfoot's own rows) and `HTMLTableRowElement.sectionRowIndex` (a `tr`
// that is a direct child of `table`, HTML LS's "table" bucket, shares this
// group's numbering with `tbody` children rather than getting its own).
function _lumen_table_middle_rows(table_nid) {
    var kids = _lumen_element_child_nids(table_nid);
    var out = [];
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_html_tag(kids[i], 'TR')) {
            out.push(kids[i]);
        } else if (_lumen_is_html_tag(kids[i], 'TBODY')) {
            var trs = _lumen_element_child_nids(kids[i]);
            for (var j = 0; j < trs.length; j++) {
                if (_lumen_is_html_tag(trs[j], 'TR')) out.push(trs[j]);
            }
        }
    }
    return out;
}
// The rows a `thead`/`tbody`/`tfoot` element itself directly owns — used both
// for that section's own `.rows` and as one third of the table's `.rows`.
function _lumen_section_rows(section_nid) {
    var kids = _lumen_element_child_nids(section_nid);
    var out = [];
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_html_tag(kids[i], 'TR')) out.push(kids[i]);
    }
    return out;
}
// HTML LS §4.9.11 `HTMLTableElement.rows`: thead's rows, then the "table or
// tbody" middle bucket, then tfoot's rows — each section contributing in tree
// order among possibly-multiple same-kind sections.
function _lumen_table_rows(table_nid) {
    var kids = _lumen_element_child_nids(table_nid);
    var theadRows = [], tfootRows = [];
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_html_tag(kids[i], 'THEAD')) {
            var arr = theadRows;
        } else if (_lumen_is_html_tag(kids[i], 'TFOOT')) {
            arr = tfootRows;
        } else {
            continue;
        }
        var trs = _lumen_element_child_nids(kids[i]);
        for (var j = 0; j < trs.length; j++) {
            if (_lumen_is_html_tag(trs[j], 'TR')) arr.push(trs[j]);
        }
    }
    return theadRows.concat(_lumen_table_middle_rows(table_nid), tfootRows);
}
function _lumen_row_cells(row_nid) {
    var kids = _lumen_element_child_nids(row_nid);
    var out = [];
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_html_tag(kids[i], 'TD') || _lumen_is_html_tag(kids[i], 'TH')) out.push(kids[i]);
    }
    return out;
}
// First direct child of `parent_nid` (any node type — text nodes included,
// see the `caption` getter/setter below, whose spec insertion point is "the
// first child", not "the first element child") whose tag is `tag`.
function _lumen_table_child_of_tag(parent_nid, tag) {
    var kids = _lumen_get_children(parent_nid);
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_html_tag(kids[i], tag)) return kids[i];
    }
    return -1;
}
// HTML LS §4.9.1 `createTHead`/the `tHead` setter: insertion point is
// immediately before the first ELEMENT child that is neither caption nor
// colgroup (intervening text nodes stay where they are), or the end of the
// table if there is no such element.
function _lumen_table_thead_insert_ref(table_nid) {
    var kids = _lumen_element_child_nids(table_nid);
    for (var i = 0; i < kids.length; i++) {
        if (!_lumen_is_html_tag(kids[i], 'CAPTION') && !_lumen_is_html_tag(kids[i], 'COLGROUP')) {
            return kids[i];
        }
    }
    return -1;
}
// `createTBody`: inserted immediately after the last tbody child, or at the
// end of the table if there is none.
function _lumen_table_tbody_insert_ref(table_nid) {
    var kids = _lumen_element_child_nids(table_nid);
    var lastIdx = -1;
    for (var i = 0; i < kids.length; i++) {
        if (_lumen_is_html_tag(kids[i], 'TBODY')) lastIdx = i;
    }
    if (lastIdx === -1) return -1;
    return (lastIdx + 1 < kids.length) ? kids[lastIdx + 1] : -1;
}

Object.defineProperty(HTMLTableElement.prototype, 'rows', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return _lumen_make_nid_collection(function() { return n === -1 ? [] : _lumen_table_rows(n); },
                                          HTMLCollection.prototype);
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLTableElement.prototype, 'tBodies', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return _lumen_make_nid_collection(function() {
            if (n === -1) return [];
            return _lumen_element_child_nids(n).filter(function(c) { return _lumen_is_html_tag(c, 'TBODY'); });
        }, HTMLCollection.prototype);
    },
    enumerable: true, configurable: true,
});
// The `caption`/`tHead`/`tFoot` setters mirror the WebIDL binding for a
// nullable interface-typed attribute: the interface-membership check
// (`instanceof`) runs first and throws TypeError on mismatch (a plain `div`
// is not even an `HTMLTableSectionElement`); only once that passes does the
// spec-prose "is its local name actually thead/tfoot" check run, and THAT one
// throws HierarchyRequestError -- a `tbody` passed as `tHead` IS an
// `HTMLTableSectionElement` (thead/tbody/tfoot share one interface), so it
// clears the TypeError gate and fails at the second, DOM-level gate instead
// (`tHead.html`/`tFoot.html` assert exactly this split).
Object.defineProperty(HTMLTableElement.prototype, 'caption', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var c = _lumen_table_child_of_tag(n, 'CAPTION');
        return c === -1 ? null : _lumen_make_element(c);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        if (v !== null && !(v instanceof HTMLTableCaptionElement)) {
            throw new TypeError("HTMLTableElement.caption: value must be a caption element or null");
        }
        // BUG-325-style pre-insert validity: `v` would become both an ancestor
        // and a descendant of `this` if it already contains this table
        // (`caption-methods.html`'s "rethrows exception" case builds exactly
        // that cycle before assigning).
        if (v !== null && _lumen_node_contains(v, this)) {
            throw new DOMException("HTMLTableElement.caption: the new caption contains this table", 'HierarchyRequestError');
        }
        var existing = _lumen_table_child_of_tag(n, 'CAPTION');
        if (existing !== -1) _lumen_remove_child(n, existing);
        if (v !== null) {
            var kids = _lumen_get_children(n);
            if (kids.length > 0) _lumen_insert_before(n, v.__nid__, kids[0]);
            else _lumen_append_child(n, v.__nid__);
        }
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLTableElement.prototype, 'tHead', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var t = _lumen_table_child_of_tag(n, 'THEAD');
        return t === -1 ? null : _lumen_make_element(t);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        if (v !== null && !(v instanceof HTMLTableSectionElement)) {
            throw new TypeError("HTMLTableElement.tHead: value must be a thead element or null");
        }
        if (v !== null && (_lumen_get_tag_name(v.__nid__) || '').toUpperCase() !== 'THEAD') {
            throw new DOMException("HTMLTableElement.tHead: value is not a thead element", 'HierarchyRequestError');
        }
        if (v !== null && _lumen_node_contains(v, this)) {
            throw new DOMException("HTMLTableElement.tHead: the new thead contains this table", 'HierarchyRequestError');
        }
        var existing = _lumen_table_child_of_tag(n, 'THEAD');
        if (existing !== -1) _lumen_remove_child(n, existing);
        if (v !== null) {
            var ref = _lumen_table_thead_insert_ref(n);
            if (ref === -1) _lumen_append_child(n, v.__nid__);
            else _lumen_insert_before(n, v.__nid__, ref);
        }
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLTableElement.prototype, 'tFoot', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var t = _lumen_table_child_of_tag(n, 'TFOOT');
        return t === -1 ? null : _lumen_make_element(t);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        if (v !== null && !(v instanceof HTMLTableSectionElement)) {
            throw new TypeError("HTMLTableElement.tFoot: value must be a tfoot element or null");
        }
        if (v !== null && (_lumen_get_tag_name(v.__nid__) || '').toUpperCase() !== 'TFOOT') {
            throw new DOMException("HTMLTableElement.tFoot: value is not a tfoot element", 'HierarchyRequestError');
        }
        if (v !== null && _lumen_node_contains(v, this)) {
            throw new DOMException("HTMLTableElement.tFoot: the new tfoot contains this table", 'HierarchyRequestError');
        }
        var existing = _lumen_table_child_of_tag(n, 'TFOOT');
        if (existing !== -1) {
            // Replace in place when one is already present, matching `tFoot.html`'s
            // expectation that reassigning keeps the same sibling position.
            if (v !== null) _lumen_insert_before(n, v.__nid__, existing);
            _lumen_remove_child(n, existing);
        } else if (v !== null) {
            _lumen_append_child(n, v.__nid__);
        }
    },
    enumerable: true, configurable: true,
});
HTMLTableElement.prototype.createCaption = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('createCaption: not a live table element');
    var existing = _lumen_table_child_of_tag(n, 'CAPTION');
    if (existing !== -1) return _lumen_make_element(existing);
    var capNid = _lumen_create_element('caption');
    var kids = _lumen_get_children(n);
    if (kids.length > 0) _lumen_insert_before(n, capNid, kids[0]);
    else _lumen_append_child(n, capNid);
    return _lumen_make_element(capNid);
};
HTMLTableElement.prototype.deleteCaption = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return;
    var existing = _lumen_table_child_of_tag(n, 'CAPTION');
    if (existing !== -1) _lumen_remove_child(n, existing);
};
HTMLTableElement.prototype.createTHead = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('createTHead: not a live table element');
    var existing = _lumen_table_child_of_tag(n, 'THEAD');
    if (existing !== -1) return _lumen_make_element(existing);
    var theadNid = _lumen_create_element('thead');
    var ref = _lumen_table_thead_insert_ref(n);
    if (ref === -1) _lumen_append_child(n, theadNid);
    else _lumen_insert_before(n, theadNid, ref);
    return _lumen_make_element(theadNid);
};
HTMLTableElement.prototype.deleteTHead = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return;
    var existing = _lumen_table_child_of_tag(n, 'THEAD');
    if (existing !== -1) _lumen_remove_child(n, existing);
};
HTMLTableElement.prototype.createTFoot = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('createTFoot: not a live table element');
    var existing = _lumen_table_child_of_tag(n, 'TFOOT');
    if (existing !== -1) return _lumen_make_element(existing);
    var tfootNid = _lumen_create_element('tfoot');
    _lumen_append_child(n, tfootNid);
    return _lumen_make_element(tfootNid);
};
HTMLTableElement.prototype.deleteTFoot = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return;
    var existing = _lumen_table_child_of_tag(n, 'TFOOT');
    if (existing !== -1) _lumen_remove_child(n, existing);
};
// `createTBody` always mints a new element -- unlike caption/thead/tfoot it
// never returns an existing one (`createTBody.html`: two pre-existing tbodies
// still get a third one appended after them).
HTMLTableElement.prototype.createTBody = function() {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('createTBody: not a live table element');
    var tbodyNid = _lumen_create_element('tbody');
    var ref = _lumen_table_tbody_insert_ref(n);
    if (ref === -1) _lumen_append_child(n, tbodyNid);
    else _lumen_insert_before(n, tbodyNid, ref);
    return _lumen_make_element(tbodyNid);
};
// HTML LS §4.9.11 `insertRow(index)`: `rows`-relative index; an empty table
// gets a fresh (or the last existing) tbody, everything else keeps the target
// row's own parent (a table-direct `tr` stays a table-direct `tr`).
HTMLTableElement.prototype.insertRow = function(index) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('insertRow: not a live table element');
    var idx = Math.trunc(Number(index === undefined ? -1 : index));
    if (!isFinite(idx)) idx = -1;
    var rows = _lumen_table_rows(n);
    if (idx < -1 || idx > rows.length) {
        throw new DOMException('insertRow: index out of range', 'IndexSizeError');
    }
    var trNid = _lumen_create_element('tr');
    if (rows.length === 0) {
        var kids = _lumen_element_child_nids(n);
        var lastTbody = -1;
        for (var i = 0; i < kids.length; i++) {
            if (_lumen_is_html_tag(kids[i], 'TBODY')) lastTbody = kids[i];
        }
        if (lastTbody === -1) {
            lastTbody = _lumen_create_element('tbody');
            _lumen_append_child(n, lastTbody);
        }
        _lumen_append_child(lastTbody, trNid);
    } else if (idx === -1 || idx === rows.length) {
        var lastParent = _lumen_u2n(_lumen_get_parent(rows[rows.length - 1]));
        _lumen_append_child(lastParent, trNid);
    } else {
        var ithParent = _lumen_u2n(_lumen_get_parent(rows[idx]));
        _lumen_insert_before(ithParent, trNid, rows[idx]);
    }
    return _lumen_make_element(trNid);
};
HTMLTableElement.prototype.deleteRow = function(index) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return;
    var idx = Math.trunc(Number(index === undefined ? -1 : index));
    if (!isFinite(idx)) idx = -1;
    var rows = _lumen_table_rows(n);
    if (idx < -1 || idx >= rows.length) {
        throw new DOMException('deleteRow: index out of range', 'IndexSizeError');
    }
    var target = (idx === -1) ? rows[rows.length - 1] : rows[idx];
    if (target === undefined) return;
    var parent = _lumen_u2n(_lumen_get_parent(target));
    if (parent !== null) _lumen_remove_child(parent, target);
};

// ── <thead>/<tbody>/<tfoot> (shared `HTMLTableSectionElement` interface) ─────
Object.defineProperty(HTMLTableSectionElement.prototype, 'rows', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return _lumen_make_nid_collection(function() { return n === -1 ? [] : _lumen_section_rows(n); },
                                          HTMLCollection.prototype);
    },
    enumerable: true, configurable: true,
});
HTMLTableSectionElement.prototype.insertRow = function(index) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('insertRow: not a live element');
    var idx = Math.trunc(Number(index === undefined ? -1 : index));
    if (!isFinite(idx)) idx = -1;
    var rows = _lumen_section_rows(n);
    if (idx < -1 || idx > rows.length) {
        throw new DOMException('insertRow: index out of range', 'IndexSizeError');
    }
    var trNid = _lumen_create_element('tr');
    if (idx === -1 || idx === rows.length) _lumen_append_child(n, trNid);
    else _lumen_insert_before(n, trNid, rows[idx]);
    return _lumen_make_element(trNid);
};
HTMLTableSectionElement.prototype.deleteRow = function(index) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return;
    var idx = Math.trunc(Number(index === undefined ? -1 : index));
    if (!isFinite(idx)) idx = -1;
    var rows = _lumen_section_rows(n);
    if (idx < -1 || idx >= rows.length) {
        throw new DOMException('deleteRow: index out of range', 'IndexSizeError');
    }
    var target = (idx === -1) ? rows[rows.length - 1] : rows[idx];
    if (target !== undefined) _lumen_remove_child(n, target);
};

// ── <tr> (HTMLTableRowElement) ────────────────────────────────────────────
Object.defineProperty(HTMLTableRowElement.prototype, 'cells', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return _lumen_make_nid_collection(function() { return n === -1 ? [] : _lumen_row_cells(n); },
                                          HTMLCollection.prototype);
    },
    enumerable: true, configurable: true,
});
// `rowIndex`: position within the OWNING TABLE's whole `.rows` (thead+middle+
// tfoot); -1 if the row is not part of a table at all (`rowIndex.html`).
Object.defineProperty(HTMLTableRowElement.prototype, 'rowIndex', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return -1;
        var parent = _lumen_u2n(_lumen_get_parent(n));
        if (parent === null) return -1;
        var table = -1;
        if (_lumen_is_html_tag(parent, 'TABLE')) {
            table = parent;
        } else if (_lumen_is_html_tag(parent, 'THEAD') || _lumen_is_html_tag(parent, 'TBODY')
                   || _lumen_is_html_tag(parent, 'TFOOT')) {
            var grandparent = _lumen_u2n(_lumen_get_parent(parent));
            if (grandparent !== null && _lumen_is_html_tag(grandparent, 'TABLE')) table = grandparent;
        }
        return table === -1 ? -1 : _lumen_table_rows(table).indexOf(n);
    },
    enumerable: true, configurable: true,
});
// `sectionRowIndex`: position within the immediately-enclosing group -- the
// section's own rows for thead/tbody/tfoot children, but the table-wide
// "middle bucket" (§`_lumen_table_middle_rows`) for a `tr` that is a direct
// child of `table` itself (`sectionRowIndex.html`'s "implicit tbody" cases).
Object.defineProperty(HTMLTableRowElement.prototype, 'sectionRowIndex', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return -1;
        var parent = _lumen_u2n(_lumen_get_parent(n));
        if (parent === null) return -1;
        if (_lumen_is_html_tag(parent, 'TABLE')) return _lumen_table_middle_rows(parent).indexOf(n);
        if (_lumen_is_html_tag(parent, 'THEAD') || _lumen_is_html_tag(parent, 'TBODY')
            || _lumen_is_html_tag(parent, 'TFOOT')) {
            return _lumen_section_rows(parent).indexOf(n);
        }
        return -1;
    },
    enumerable: true, configurable: true,
});
HTMLTableRowElement.prototype.insertCell = function(index) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) throw new TypeError('insertCell: not a live element');
    var idx = Math.trunc(Number(index === undefined ? -1 : index));
    if (!isFinite(idx)) idx = -1;
    var cells = _lumen_row_cells(n);
    if (idx < -1 || idx > cells.length) {
        throw new DOMException('insertCell: index out of range', 'IndexSizeError');
    }
    var tdNid = _lumen_create_element('td');
    if (idx === -1 || idx === cells.length) _lumen_append_child(n, tdNid);
    else _lumen_insert_before(n, tdNid, cells[idx]);
    return _lumen_make_element(tdNid);
};
HTMLTableRowElement.prototype.deleteCell = function(index) {
    var n = _lumen_reflect_nid(this);
    if (n === -1) return;
    var idx = Math.trunc(Number(index === undefined ? -1 : index));
    if (!isFinite(idx)) idx = -1;
    var cells = _lumen_row_cells(n);
    if (idx < -1 || idx >= cells.length) {
        throw new DOMException('deleteCell: index out of range', 'IndexSizeError');
    }
    var target = (idx === -1) ? cells[cells.length - 1] : cells[idx];
    if (target !== undefined) _lumen_remove_child(n, target);
};
// HTML LS §4.9.10 `HTMLTableCellElement.cellIndex`: -1 without a `tr` parent
// (own or via an intervening non-HTML/non-tr element), else this cell's
// position among the row's OWN td/th children (`cellIndex.html`).
Object.defineProperty(HTMLTableCellElement.prototype, 'cellIndex', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return -1;
        var parent = _lumen_u2n(_lumen_get_parent(n));
        if (parent === null || !_lumen_is_html_tag(parent, 'TR')) return -1;
        return _lumen_row_cells(parent).indexOf(n);
    },
    enumerable: true, configurable: true,
});

// ── Text selection on <input>/<textarea> (HTML LS §4.10.5.4) ─────────────────
function _lumen_selection_applies(nid) {
    var tag = (_lumen_get_tag_name(nid) || '').toUpperCase();
    if (tag === 'TEXTAREA') return true;
    if (tag !== 'INPUT') return false;
    // Invalid/missing `type` falls back to the text state, which IS selectable.
    return _LUMEN_SELECTABLE_INPUT_TYPES[_lumen_input_canonical_type(nid)] === 1;
}
// The selection lives in the document (`_lumen_get_text_selection`), shared
// with the shell's caret: Home/Shift+arrows/typing there show up here, and
// `setSelectionRange()` here moves the caret there. Offsets are UTF-16 units.
var _LUMEN_SELECTION_DIRS = ['none', 'forward', 'backward'];
function _lumen_selection_of(nid) {
    var raw = _lumen_u2n(_lumen_get_text_selection(nid));
    var len = String(_lumen_make_element(nid).value || '').length;
    // No stored selection → collapsed caret at offset 0 (a fresh or cloned
    // control has not been focused/selected yet).
    if (raw === null) return { start: 0, end: 0, direction: 'none' };
    var p = String(raw).split(',');
    var start = Math.min(Number(p[0]), len), end = Math.min(Number(p[1]), len);
    return { start: Math.min(start, end), end: end, direction: _LUMEN_SELECTION_DIRS[Number(p[2])] || 'none' };
}
// Named `_lumen_set_text_selection`, not `…_set_selection`: the latter is the
// native that drives the *document* selection (`window.getSelection()`), and a
// same-named shim function would shadow it for the whole page.
//
// `select` event (HTML LS §4.10.5.4 step 4 / UI Events): queued as a task,
// coalesced per element — several selection writes in one task produce a
// single event, and it never fires synchronously from the setter.
var _lumen_select_event_pending = {};
function _lumen_queue_select_event(nid) {
    if (_lumen_select_event_pending[nid]) return;
    _lumen_select_event_pending[nid] = true;
    Promise.resolve().then(function() {
        delete _lumen_select_event_pending[nid];
        _lumen_dispatch_rich(nid, new Event('select', {
            bubbles: true, cancelable: false, isTrusted: true
        }));
    });
}
function _lumen_set_text_selection(nid, start, end, direction) {
    var len = String(_lumen_make_element(nid).value || '').length;
    start = Math.trunc(Number(start)); if (!isFinite(start) || start < 0) start = 0;
    end   = Math.trunc(Number(end));   if (!isFinite(end)   || end   < 0) end   = 0;
    if (start > len) start = len;
    if (end > len) end = len;
    if (end < start) start = end;
    var dir = (direction === 'forward') ? 1 : (direction === 'backward') ? 2 : 0;
    var prev = _lumen_selection_of(nid);
    var prevDir = (prev.direction === 'forward') ? 1 : (prev.direction === 'backward') ? 2 : 0;
    var changed = prev.start !== start || prev.end !== end || prevDir !== dir;
    _lumen_set_text_selection_native(nid, start, end, dir);
    // §4.10.5.4 step 4: queue a `select` event when the selection actually moves.
    if (changed) _lumen_queue_select_event(nid);
}
[HTMLInputElement.prototype, HTMLTextAreaElement.prototype].forEach(function(_p) {
    ['selectionStart', 'selectionEnd'].forEach(function(_prop) {
        var key = (_prop === 'selectionStart') ? 'start' : 'end';
        Object.defineProperty(_p, _prop, {
            get: function() {
                var n = _lumen_reflect_nid(this);
                if (n === -1 || !_lumen_selection_applies(n)) return null;
                return _lumen_selection_of(n)[key];
            },
            set: function(v) {
                var n = _lumen_reflect_nid(this);
                if (n === -1) return;
                if (!_lumen_selection_applies(n)) {
                    throw new DOMException(
                        'The input element\'s type (' + this.type + ') does not support selection',
                        'InvalidStateError');
                }
                var s = _lumen_selection_of(n);
                if (key === 'start') _lumen_set_text_selection(n, v, Math.max(Number(v) || 0, s.end), s.direction);
                else _lumen_set_text_selection(n, s.start, v, s.direction);
            },
            enumerable: true, configurable: true,
        });
    });
    Object.defineProperty(_p, 'selectionDirection', {
        get: function() {
            var n = _lumen_reflect_nid(this);
            if (n === -1 || !_lumen_selection_applies(n)) return null;
            return _lumen_selection_of(n).direction;
        },
        set: function(v) {
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            if (!_lumen_selection_applies(n)) {
                throw new DOMException(
                    'The input element\'s type (' + this.type + ') does not support selection',
                    'InvalidStateError');
            }
            var s = _lumen_selection_of(n);
            _lumen_set_text_selection(n, s.start, s.end, String(v));
        },
        enumerable: true, configurable: true,
    });
    _p.setSelectionRange = function(start, end, direction) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        if (!_lumen_selection_applies(n)) {
            throw new DOMException(
                'setSelectionRange does not apply to this input type', 'InvalidStateError');
        }
        _lumen_set_text_selection(n, start, end, direction);
    };
    _p.select = function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1 || !_lumen_selection_applies(n)) return;
        var len = String(this.value || '').length;
        _lumen_set_text_selection(n, 0, len, 'none');
    };
    _p.setRangeText = function(replacement, start, end, mode) {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return;
        if (arguments.length === 0) {
            throw new TypeError('Failed to execute \'setRangeText\' on \'HTMLInputElement\': 1 argument required, but only 0 present.');
        }
        if (!_lumen_selection_applies(n)) {
            throw new DOMException(
                'setRangeText does not apply to this input type', 'InvalidStateError');
        }
        var s = _lumen_selection_of(n);
        var from = (start === undefined) ? s.start : Math.trunc(Number(start));
        var to   = (end   === undefined) ? s.end   : Math.trunc(Number(end));
        if (!isFinite(from)) from = 0;
        if (!isFinite(to)) to = 0;
        if (from < 0) from = 0;
        if (to < 0) to = 0;
        if (from > to) {
            throw new DOMException(
                'The index is not in the allowed range.', 'IndexSizeError');
        }
        var selMode = (mode === undefined) ? 'preserve' : String(mode);
        if (selMode !== 'select' && selMode !== 'start' && selMode !== 'end' && selMode !== 'preserve') {
            throw new TypeError('Failed to execute \'setRangeText\': The provided value \' ' + selMode + '\' is not a valid enum value of type SelectionMode.');
        }
        var val = String(this.value || '');
        var vlen = val.length;
        if (from > vlen) from = vlen;
        if (to > vlen) to = vlen;
        var repl = String(replacement);
        // Write the dirty value directly — NOT through the `.value` setter,
        // whose selection-to-end reset would fabricate a selection change
        // (and a spurious `select` event on a repeated identical call).
        var newRaw = val.slice(0, from) + repl + val.slice(to);
        // <textarea> has no value sanitization; <input> applies its type's.
        var newVal = ((_lumen_get_tag_name(n) || '').toUpperCase() === 'INPUT')
            ? _lumen_input_sanitize_value(n, newRaw) : newRaw;
        _lumen_set_dirty_value(n, newVal);
        var newEnd = from + repl.length;
        var mapPos = function(pos, isEnd) {
            // «preserve»: positions before the replaced range keep their
            // offset, positions after it shift by the length delta, positions
            // inside it collapse to the end of the inserted text. The end
            // offset is exclusive, so `pos === to` still counts as inside.
            if (pos <= from) return pos;
            if (isEnd ? pos > to : pos >= to) {
                return pos - (to - from) + repl.length;
            }
            return newEnd;
        };
        var tStart, tEnd, tDir;
        if (selMode === 'start') { tStart = from; tEnd = from; tDir = 'none'; }
        else if (selMode === 'end') { tStart = newEnd; tEnd = newEnd; tDir = 'none'; }
        else if (selMode === 'preserve') {
            tStart = mapPos(s.start, false); tEnd = mapPos(s.end, true); tDir = s.direction;
        } else { tStart = from; tEnd = newEnd; tDir = 'none'; }
        var dirCode = (tDir === 'forward') ? 1 : (tDir === 'backward') ? 2 : 0;
        var prevDir = (s.direction === 'forward') ? 1 : (s.direction === 'backward') ? 2 : 0;
        _lumen_set_text_selection_native(n, tStart, tEnd, dirCode);
        // §4.10.5.4 step 4: `select` event only when the selection moved.
        if (tStart !== s.start || tEnd !== s.end || dirCode !== prevDir) {
            _lumen_queue_select_event(n);
        }
    };
});

// ── Remaining HTMLInputElement bits that are state, not reflection ───────────
Object.defineProperty(HTMLInputElement.prototype, 'indeterminate', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return n === -1 ? false : !!_lumen_u2n(_lumen_get_indeterminate(n));
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n !== -1) _lumen_set_indeterminate(n, !!v);
    },
    enumerable: true, configurable: true,
});
// `files` is `null` for every type but `file`. Lumen has no file picker yet, so
// a file input reports an empty FileList rather than a fabricated one.
Object.defineProperty(HTMLInputElement.prototype, 'files', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var t = _lumen_u2n(_lumen_get_attr(n, 'type'));
        if (t === null || String(t).toLowerCase() !== 'file') return null;
        var empty = { length: 0, item: function() { return null; } };
        return empty;
    },
    enumerable: true, configurable: true,
});
// `list` points at the <datalist> named by the `list` attribute (HTML LS §4.10.5).
Object.defineProperty(HTMLInputElement.prototype, 'list', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        if (n === -1) return null;
        var ref = _lumen_u2n(_lumen_get_attr(n, 'list'));
        if (ref === null || String(ref) === '') return null;
        var el = _lumen_u2n(_lumen_get_element_by_id(String(ref)));
        if (el === null) return null;
        return (_lumen_get_tag_name(el) || '').toUpperCase() === 'DATALIST'
            ? _lumen_make_element(el) : null;
    },
    enumerable: true, configurable: true,
});
// `defaultValue` on <textarea> is its child text, not a content attribute
// (HTML LS §4.10.11) — so it cannot be a reflection-table row.
Object.defineProperty(HTMLTextAreaElement.prototype, 'defaultValue', {
    get: function() {
        var n = _lumen_reflect_nid(this);
        return n === -1 ? '' : _lumen_get_text_content(n);
    },
    set: function(v) {
        var n = _lumen_reflect_nid(this);
        if (n !== -1) _lumen_set_text_content(n, String(v));
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLTextAreaElement.prototype, 'textLength', {
    get: function() { return String(this.value || '').length; },
    enumerable: true, configurable: true,
});
// ── HTML LS §4.10.5.4 — value↔number conversions ────────────────────────────
// «value as number»/«value as date»/stepUp/stepDown share one set of
// conversions: date/month/week/time/datetime-local count milliseconds (month
// counts months since 1970-01), number/range plain floats.
var _LUMEN_STEP_TYPES = { date: 1, 'datetime-local': 1, month: 1, number: 1, range: 1, time: 1, week: 1 };
var _LUMEN_STEP_SCALE = { date: 86400000, 'datetime-local': 1000, month: 1, number: 1, range: 1, time: 1000, week: 604800000 };
var _LUMEN_STEP_DEFAULT = { date: 1, 'datetime-local': 60, month: 1, number: 1, range: 1, time: 60, week: 1 };
var _LUMEN_DATE_TYPES = { date: 1, 'datetime-local': 1, month: 1, time: 1, week: 1 };
// «default step base» — the grid stepUp/stepDown align to when no `min`
// applies. Week's is the Monday of 1970-W01, not the epoch Thursday.
var _LUMEN_STEP_BASE_DEFAULT = { week: -259200000 };

// Days-from-civil / civil-from-days (proleptic Gregorian, Howard Hinnant).
function _lumen_days_from_civil(y, m, d) {
    y -= m <= 2 ? 1 : 0;
    var era = Math.floor((y >= 0 ? y : y - 399) / 400);
    var yoe = y - era * 400;
    var doy = Math.floor((153 * (m + (m > 2 ? -3 : 9)) + 2) / 5) + d - 1;
    var doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
    return era * 146097 + doe - 719468;
}
function _lumen_civil_from_days(z) {
    z += 719468;
    var era = Math.floor((z >= 0 ? z : z - 146096) / 146097);
    var doe = z - era * 146097;
    var yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
    var y = yoe + era * 400;
    var doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
    var mp = Math.floor((5 * doy + 2) / 153);
    var d = doy - Math.floor((153 * mp + 2) / 5) + 1;
    var m = mp + (mp < 10 ? 3 : -9);
    return { y: y + (m <= 2 ? 1 : 0), m: m, d: d };
}
function _lumen_pad2(n) { return (n < 10 ? '0' : '') + n; }
function _lumen_pad4(y) {
    var s = String(Math.abs(y));
    while (s.length < 4) s = '0' + s;
    return (y < 0 ? '-' : '') + s;
}
// ISO-8601 week helpers: week 1 is the week containing Jan 4.
function _lumen_isoday_of_days(days) {
    // 1970-01-01 was a Thursday (ISO day 4); Monday=1 … Sunday=7.
    return (((days + 3) % 7) + 7) % 7 + 1;
}
function _lumen_week1_monday_ms(y) {
    var jan4 = _lumen_days_from_civil(y, 1, 4) * 86400000;
    return jan4 - (_lumen_isoday_of_days(Math.floor(jan4 / 86400000)) - 1) * 86400000;
}
// String → «value as number» for one input type; NaN when not convertible.
function _lumen_input_str_to_number(t, s) {
    switch (t) {
        case 'number': case 'range':
            return _lumen_is_valid_float(s) ? Number(s) : NaN;
        case 'date': {
            var d = _lumen_parse_valid_date(s);
            return d === null ? NaN : _lumen_days_from_civil(d.y, d.m, d.d) * 86400000;
        }
        case 'month': {
            var mo = _lumen_parse_valid_month(s);
            return mo === null ? NaN : (mo.y - 1970) * 12 + (mo.m - 1);
        }
        case 'week': {
            var w = _lumen_parse_valid_week(s);
            if (w === null) return NaN;
            return _lumen_week1_monday_ms(w.y) + (w.w - 1) * 604800000;
        }
        case 'time': {
            var m = /^(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?$/.exec(s);
            if (!m) return NaN;
            var h = Number(m[1]), mi = Number(m[2]);
            if (h > 23 || mi > 59) return NaN;
            var sec = m[3] === undefined ? 0 : Number(m[3]);
            if (sec > 59) return NaN;
            var frac = m[4] ? Number(m[4].padEnd(3, '0')) : 0;
            return ((h * 60 + mi) * 60 + sec) * 1000 + frac;
        }
        case 'datetime-local': {
            var sep = s.indexOf('T') >= 0 ? 'T' : (s.indexOf(' ') >= 0 ? ' ' : null);
            if (sep === null) return NaN;
            var i = s.indexOf(sep);
            var dd = _lumen_parse_valid_date(s.slice(0, i));
            var tt = _lumen_input_str_to_number('time', s.slice(i + 1));
            if (dd === null || !isFinite(tt)) return NaN;
            return _lumen_days_from_civil(dd.y, dd.m, dd.d) * 86400000 + tt;
        }
        default:
            return NaN;
    }
}
// «value as number» → string for one input type; '' when unrepresentable.
function _lumen_number_to_input_str(t, num) {
    if (!isFinite(num)) return '';
    switch (t) {
        case 'number': case 'range':
            return _lumen_float_repr(num);
        case 'date': {
            var days = Math.floor(num / 86400000);
            var c = _lumen_civil_from_days(days);
            return (c.y >= 1 && c.y <= 275760)
                ? _lumen_pad4(c.y) + '-' + _lumen_pad2(c.m) + '-' + _lumen_pad2(c.d) : '';
        }
        case 'month': {
            var n = Math.floor(num);
            var y = 1970 + Math.floor(n / 12);
            var mo = n - Math.floor(n / 12) * 12 + 1;
            return (y >= 1 && y <= 275760) ? _lumen_pad4(y) + '-' + _lumen_pad2(mo) : '';
        }
        case 'week': {
            var dayMs = Math.floor(num / 86400000) * 86400000;
            var isodow = _lumen_isoday_of_days(Math.floor(dayMs / 86400000));
            var thursday = dayMs + (4 - isodow) * 86400000;
            var iy = _lumen_civil_from_days(Math.floor(thursday / 86400000)).y;
            if (iy < 1 || iy > 275760) return '';
            var wk = Math.round((thursday - _lumen_week1_monday_ms(iy)) / 604800000) + 1;
            return _lumen_pad4(iy) + '-W' + _lumen_pad2(wk);
        }
        case 'time': {
            var tms = ((num % 86400000) + 86400000) % 86400000;
            var h = Math.floor(tms / 3600000);
            var mi = Math.floor(tms / 60000) % 60;
            var sec = Math.floor(tms / 1000) % 60;
            var msec = Math.floor(tms % 1000);
            var frac = msec ? '.' + String(msec + 1000).slice(1).replace(/0+$/, '') : '';
            var base = _lumen_pad2(h) + ':' + _lumen_pad2(mi);
            return (sec === 0 && frac === '') ? base : base + ':' + _lumen_pad2(sec) + frac;
        }
        case 'datetime-local': {
            var days = Math.floor(num / 86400000);
            var rem = num - days * 86400000;
            var dc = _lumen_civil_from_days(days);
            if (dc.y < 1 || dc.y > 275760) return '';
            var dateStr = _lumen_pad4(dc.y) + '-' + _lumen_pad2(dc.m) + '-' + _lumen_pad2(dc.d);
            var timeNum = _lumen_number_to_input_str('time', rem);
            return timeNum === '' ? '' : dateStr + 'T' + timeNum;
        }
        default:
            return '';
    }
}
function _lumen_input_value_number(nid) {
    var t = _lumen_input_canonical_type(nid);
    if (!_LUMEN_STEP_TYPES[t]) return NaN;
    var el = _lumen_make_element(nid);
    return _lumen_input_str_to_number(t, String(el.value || ''));
}
function _lumen_input_attr_number(nid, attr) {
    var t = _lumen_input_canonical_type(nid);
    var raw = _lumen_u2n(_lumen_get_attr(nid, attr));
    if (raw === null) return NaN;
    return _lumen_input_str_to_number(t, String(raw));
}
function _lumen_input_step_base(nid, minN) {
    if (isFinite(minN)) return minN;
    var t = _lumen_input_canonical_type(nid);
    return _LUMEN_STEP_BASE_DEFAULT[t] || 0;
}
// HTML LS §4.10.5.4 — stepUp/stepDown for the numeric input types.
[['stepUp', 1], ['stepDown', -1]].forEach(function(_e) {
    HTMLInputElement.prototype[_e[0]] = function(n) {
        var nid = _lumen_reflect_nid(this);
        if (nid === -1) return;
        var t = _lumen_input_canonical_type(nid);
        if (!_LUMEN_STEP_TYPES[t]) {
            throw new DOMException(
                'stepUp()/stepDown() do not apply to this input type', 'InvalidStateError');
        }
        var stepAttr = _lumen_u2n(_lumen_get_attr(nid, 'step'));
        if (stepAttr !== null && String(stepAttr).toLowerCase() === 'any') {
            throw new DOMException(
                'The step attribute value "any" does not allow stepping', 'InvalidStateError');
        }
        var stepVal = _LUMEN_STEP_DEFAULT[t];
        if (stepAttr !== null) {
            var p = Number(stepAttr);
            if (isFinite(p) && p > 0) stepVal = p;
        }
        var allowed = stepVal * _LUMEN_STEP_SCALE[t];
        var minN = _lumen_input_attr_number(nid, 'min');
        var maxN = _lumen_input_attr_number(nid, 'max');
        if (isFinite(minN) && isFinite(maxN) && minN > maxN) return;
        var count = (n === undefined) ? 1 : Number(n);
        if (!isFinite(count)) count = 1;
        var base = _lumen_input_step_base(nid, minN);
        var cur = _lumen_input_value_number(nid);
        if (!isFinite(cur)) cur = base;
        // Align to the step grid in the direction of the step: a value that
        // is not an integral multiple of `allowed` from `base` moves to the
        // nearest grid point on that side.
        var q = (cur - base) / allowed;
        var frac = q - Math.floor(q);
        var EPS = 1e-9;
        var aligned;
        if (frac < EPS || frac > 1 - EPS) aligned = cur;
        else aligned = base + (_e[1] > 0 ? Math.ceil(q) : Math.floor(q)) * allowed;
        var next = aligned + count * _e[1] * allowed;
        // Clamp onto the grid inside [min, max] — the bound itself may not be
        // a legal step value (step=3, max=7 → largest legal is 6).
        if (isFinite(minN) && next < minN) {
            next = base + Math.ceil((minN - base) / allowed - EPS) * allowed;
        }
        if (isFinite(maxN) && next > maxN) {
            next = base + Math.floor((maxN - base) / allowed + EPS) * allowed;
        }
        this.value = _lumen_number_to_input_str(t, next);
        _lumen_fire_input_and_change(nid);
    };
});
// HTML LS §4.10.5.4 — valueAsNumber/valueAsDate.
Object.defineProperty(HTMLInputElement.prototype, 'valueAsNumber', {
    get: function() {
        var nid = _lumen_reflect_nid(this);
        if (nid === -1) return NaN;
        return _lumen_input_value_number(nid);
    },
    set: function(v) {
        var nid = _lumen_reflect_nid(this);
        if (nid === -1) return;
        var t = _lumen_input_canonical_type(nid);
        if (!_LUMEN_STEP_TYPES[t]) return;
        var num = Number(v);
        this.value = isFinite(num) ? _lumen_number_to_input_str(t, num) : '';
    },
    enumerable: true, configurable: true,
});
Object.defineProperty(HTMLInputElement.prototype, 'valueAsDate', {
    get: function() {
        var nid = _lumen_reflect_nid(this);
        if (nid === -1) return null;
        var t = _lumen_input_canonical_type(nid);
        if (!_LUMEN_DATE_TYPES[t]) return null;
        // «value as date» for month is the first day of that month at UTC
        // midnight — month counts are not milliseconds, so convert first.
        var num = _lumen_input_value_number(nid);
        if (!isFinite(num)) return null;
        if (t === 'month') {
            var y = 1970 + Math.floor(num / 12);
            var mo = num - Math.floor(num / 12) * 12 + 1;
            num = _lumen_days_from_civil(y, mo, 1) * 86400000;
        }
        return new Date(num);
    },
    set: function(v) {
        var nid = _lumen_reflect_nid(this);
        if (nid === -1) return;
        var t = _lumen_input_canonical_type(nid);
        if (!_LUMEN_DATE_TYPES[t]) return;
        if (v === null || v === undefined) { this.value = ''; return; }
        var ms = (v instanceof Date) ? v.getTime() : NaN;
        if (!isFinite(ms)) { this.value = ''; return; }
        // month counts months, not milliseconds — convert the UTC date back.
        if (t === 'month') {
            var dc = _lumen_civil_from_days(Math.floor(ms / 86400000));
            ms = (dc.y - 1970) * 12 + (dc.m - 1);
        }
        this.value = _lumen_number_to_input_str(t, ms);
    },
    enumerable: true, configurable: true,
});

// ── Activation: HTMLElement.click() (HTML LS §4.10.19 / DOM §3.4) ────────────
// The only standard way to press a control from script, and the only way to
// start a download through a synthetic `<a download>`. Runs the full sequence:
// pre-click activation (checkbox/radio flip) → dispatch a cancelable `click` →
// activation behaviour, or undo the pre-click flip when a handler cancelled.
// Snapshot of a control's checkedness for canceled-activation restore:
// the dirty flag's exact state (`null` = still following the attribute),
// the effective value, and the indeterminate flag.
function _lumen_checked_snapshot(nid) {
    var dc = _lumen_u2n(_lumen_get_dirty_checked(nid));
    var el = _lumen_make_element(nid);
    return {
        dirty: dc === null ? null : dc,
        checked: el.checked,
        indeterminate: !!_lumen_u2n(_lumen_get_indeterminate(nid)),
    };
}
function _lumen_restore_checked_snapshot(nid, snap) {
    if (snap.dirty === null || snap.dirty === undefined) {
        _lumen_clear_dirty_checked(nid);
    } else {
        _lumen_set_dirty_checked(nid, snap.dirty);
    }
    _lumen_set_indeterminate(nid, snap.indeterminate);
}
function _lumen_pre_click_activation(nid) {
    var tag = (_lumen_get_tag_name(nid) || '').toUpperCase();
    if (tag !== 'INPUT') return null;
    var t = _lumen_u2n(_lumen_get_attr(nid, 'type'));
    t = (t === null) ? 'text' : String(t).toLowerCase();
    if (t === 'checkbox') {
        var snap = _lumen_checked_snapshot(nid);
        _lumen_set_indeterminate(nid, false);
        _lumen_make_element(nid).checked = !snap.checked;
        return { kind: 'checkbox', snap: snap };
    }
    if (t === 'radio') {
        var snapR = _lumen_checked_snapshot(nid);
        // The group member this click is about to uncheck — canceled
        // activation must hand checkedness back to it (WPT radio.html t5).
        var prev = _lumen_radio_other_checked(nid);
        _lumen_set_indeterminate(nid, false);
        _lumen_radio_select(nid);
        return { kind: 'radio', snap: snapR, prev: prev };
    }
    return null;
}
function _lumen_undo_pre_click_activation(nid, pre) {
    if (!pre) return;
    if (pre.kind === 'radio' && pre.prev !== undefined && pre.prev !== -1 &&
            pre.snap.checked === false) {
        // The click unchecked `prev`'s group sibling; restore `prev` as the
        // checked member — `_lumen_radio_select` re-clears the rest of the
        // group, which is exactly the pre-click state.
        _lumen_radio_select(pre.prev);
        _lumen_set_indeterminate(nid, pre.snap.indeterminate);
        return;
    }
    _lumen_restore_checked_snapshot(nid, pre.snap);
}
// The radio button group `nid` belongs to (HTML LS §4.10.5.1.13): same tree,
// same form owner, same non-empty `name`. Always contains `nid` itself;
// nameless radios are singletons.
function _lumen_radio_group(nid) {
    var name = _lumen_u2n(_lumen_get_attr(nid, 'name'));
    name = (name === null) ? '' : String(name);
    if (name === '') return [nid];
    var owner = _lumen_form_owner(nid);
    // «Same tree» — the root of THIS tree, which for a detached/orphan
    // subtree is that subtree's own root, not the document (WPT radio.html
    // «orphan tree» case).
    var scope = _lumen_selection_tree_root_nid(nid);
    var all = _lumen_descendant_elements(scope, []);
    var out = [];
    var foundSelf = false;
    for (var i = 0; i < all.length; i++) {
        if ((_lumen_get_tag_name(all[i]) || '').toUpperCase() !== 'INPUT') continue;
        var t = _lumen_u2n(_lumen_get_attr(all[i], 'type'));
        if (t === null || String(t).toLowerCase() !== 'radio') continue;
        var oname = _lumen_u2n(_lumen_get_attr(all[i], 'name'));
        if (oname === null || String(oname) !== name) continue;
        if (_lumen_form_owner(all[i]) !== owner) continue;
        if (all[i] === nid) foundSelf = true;
        out.push(all[i]);
    }
    if (!foundSelf) out.push(nid);
    return out;
}
// First checked member of `nid`'s group other than `nid` itself, or -1.
function _lumen_radio_other_checked(nid) {
    var g = _lumen_radio_group(nid);
    for (var i = 0; i < g.length; i++) {
        if (g[i] === nid) continue;
        var dc = _lumen_u2n(_lumen_get_dirty_checked(g[i]));
        var ck = dc !== null ? dc : _lumen_has_attr(g[i], 'checked');
        if (ck) return g[i];
    }
    return -1;
}
function _lumen_radio_select(nid) {
    var g = _lumen_radio_group(nid);
    for (var i = 0; i < g.length; i++) {
        if (g[i] !== nid) _lumen_set_dirty_checked(g[i], false);
    }
    _lumen_set_dirty_checked(nid, true);
}
// HTML LS §4.10.5.1.13 «checkedness» propagation on insertion: a checked
// radio joining a group unchecks the others — but only for the spec's
// «phenomena»: insertion into a Document, or gaining a FORM element as
// form owner. A checked radio dropped into a detached non-form subtree
// (plain div, unowned fragment) changes nothing — WPT
// `radio-disconnected-group-owner` asserts both stay checked there.
function _lumen_radio_group_post_insert(nid) {
    var stack = [nid];
    while (stack.length > 0) {
        var cur = stack.pop();
        if ((_lumen_get_tag_name(cur) || '').toUpperCase() === 'INPUT') {
            var t = _lumen_u2n(_lumen_get_attr(cur, 'type'));
            if (t !== null && String(t).toLowerCase() === 'radio' && _lumen_raw_checked(cur)) {
                var root = _lumen_selection_tree_root_nid(cur);
                var intoDocument = (root === _lumen_root_nid);
                var owner = _lumen_form_owner(cur);
                var ownerIsForm = owner !== -1 && owner !== null &&
                    (_lumen_get_tag_name(owner) || '').toUpperCase() === 'FORM';
                if (intoDocument || ownerIsForm) {
                    _lumen_radio_select(cur);
                }
            }
        }
        var kids = _lumen_get_children(cur);
        for (var i = 0; kids && i < kids.length; i++) stack.push(kids[i]);
    }
}
function _lumen_fire_input_and_change(nid) {
    // UI Events: `input` is composed (crosses shadow boundaries), `change`
    // is not — WPT `input-change-event-properties` asserts exactly that.
    // Activation-behaviour events are UA-fired: `isTrusted` is true even when
    // the activation itself came from a script `el.click()` (WPT radio.html).
    _lumen_dispatch_rich(nid, new Event('input',  { bubbles: true, cancelable: false, composed: true, isTrusted: true }));
    _lumen_dispatch_rich(nid, new Event('change', { bubbles: true, cancelable: false, composed: false, isTrusted: true }));
}
// Tags that carry an activation behaviour of their own — the table
// `_lumen_run_activation_behavior` below dispatches on, kept separate so the
// activation-target walk can ask «does this node have one» without running it.
var _LUMEN_ACTIVATABLE_TAGS = {
    INPUT: 1, BUTTON: 1, A: 1, AREA: 1, SUMMARY: 1, LABEL: 1,
};
// Interactive content with no activation behaviour of its own. The walk stops
// here rather than continuing to an ancestor: HTML LS §4.10.20 says a label
// does nothing for events targeted at its interactive-content descendants, so
// a click on the `<textarea>` inside `<label for=cb>` must not toggle `cb`.
var _LUMEN_ACTIVATION_BARRIER_TAGS = {
    SELECT: 1, TEXTAREA: 1, IFRAME: 1, EMBED: 1, OBJECT: 1,
};
// DOM Standard §2.9 «activation target»: the activation behaviour belongs to
// the nearest inclusive ancestor of the event target that has one, not to the
// target itself (BUG-837 — a click on the `<span>` inside a `<label>`, the
// `<img>` inside an `<a>` or the `<svg>` inside a `<button>` used to dispatch
// the event and then do nothing, because the tag table was consulted for the
// clicked node alone). The walk is bounded by the event path, i.e. the ancestor
// chain of `nid`. Returns -1 when nothing on the path is activatable.
function _lumen_activation_target(nid) {
    var cur = nid;
    for (var guard = 0; guard < 512; guard++) {
        if (cur === null || cur === undefined || cur === -1) return -1;
        var tag = (_lumen_get_tag_name(cur) || '').toUpperCase();
        // HTML LS §4.6.1: an `<a>`/`<area>` with no `href` is a placeholder, not
        // a hyperlink — it has no activation behaviour and is not interactive
        // content, so the walk must pass straight through it. Stopping there is
        // what made a click on the `<a>` inside a `<summary>` (the shape
        // `anchor-without-link.html` measures) reach the link branch, find no
        // `href` and silently do nothing at all.
        var activatable = _LUMEN_ACTIVATABLE_TAGS[tag] === 1
            && !((tag === 'A' || tag === 'AREA') && !_lumen_has_attr(cur, 'href'));
        if (activatable) return cur;
        if (_LUMEN_ACTIVATION_BARRIER_TAGS[tag] === 1) return -1;
        cur = _lumen_u2n(_lumen_get_parent(cur));
    }
    return -1;
}
// HTML LS §4.11.2 «summary element»: an element is *the* summary for its parent
// details only if it is that parent's FIRST summary child. A second `<summary>`
// is ordinary flow content and activating it must do nothing. Returns the parent
// `<details>` nid, or -1.
function _lumen_summary_details_parent(nid) {
    var parent = _lumen_u2n(_lumen_get_parent(nid));
    if (parent === null || (_lumen_get_tag_name(parent) || '').toUpperCase() !== 'DETAILS') return -1;
    var kids = _lumen_get_children(parent);
    for (var i = 0; i < kids.length; i++) {
        if ((_lumen_get_tag_name(kids[i]) || '').toUpperCase() !== 'SUMMARY') continue;
        return kids[i] === nid ? parent : -1;
    }
    return -1;
}
function _lumen_run_activation_behavior(nid, el) {
    var tag = (_lumen_get_tag_name(nid) || '').toUpperCase();
    // HTML LS §4.10.19: a disabled form control has no activation behaviour.
    // `click()` checks the node it was called on; now that the target may be an
    // ancestor of it, the disabled ancestor has to be checked here as well —
    // otherwise a click on the `<span>` inside `<button disabled>` would submit.
    if (_LUMEN_DISABLEABLE_TAGS[tag] === 1 && _lumen_has_attr(nid, 'disabled')) return;
    if (tag === 'INPUT') {
        var t = _lumen_u2n(_lumen_get_attr(nid, 'type'));
        t = (t === null) ? 'text' : String(t).toLowerCase();
        if (t === 'checkbox' || t === 'radio') { _lumen_fire_input_and_change(nid); return; }
        if (t === 'submit' || t === 'image') { _lumen_activate_submit(nid); return; }
        if (t === 'reset') { _lumen_activate_reset(nid); return; }
        return;
    }
    if (tag === 'BUTTON') {
        var bt = _lumen_u2n(_lumen_get_attr(nid, 'type'));
        bt = (bt === null) ? 'submit' : String(bt).toLowerCase();
        if (bt === 'submit') { _lumen_activate_submit(nid); return; }
        if (bt === 'reset') { _lumen_activate_reset(nid); return; }
        return;
    }
    if (tag === 'A' || tag === 'AREA') {
        // HTML LS §7.4.2 picks «navigate to a fragment» or «load a document» by
        // comparing URLs, not by how the navigation was started, so activating a
        // hyperlink takes exactly the same entry point as `location.href =`.
        // This used to call `_lumen_navigate` unconditionally (BUG-833), so a
        // click on a fragment-only link reloaded the whole document: no
        // `hashchange`, `location` back without the fragment, and a page that
        // clicks such a link from script looping through reloads forever.
        var href = el.href;
        var targetHref = (typeof href === 'string') ? href : '';
        if (!targetHref) {
            // SVG <a> (SVGURIReference, SVG 2 §5.7) exposes `href` as an
            // `SVGAnimatedString`, not a plain string — read the underlying
            // attribute (falling back to `xlink:href`) the same way
            // `SVGAElement.prototype.href`'s own getter does.
            try {
                var rawHref = el.getAttribute('href');
                if (rawHref === null && typeof el.getAttributeNS === 'function') {
                    rawHref = el.getAttributeNS('http://www.w3.org/1999/xlink', 'href');
                }
                if (rawHref !== null && rawHref !== undefined && String(rawHref) !== '') {
                    targetHref = _url_resolve(String(rawHref), _lumen_document_base_url());
                }
            } catch (e) {}
        }
        // HTML LS §4.6.9 "Ping": fires independently of whether navigation
        // itself succeeds, so it runs before the navigate/fragment call below.
        _lumen_fire_hyperlink_ping(nid, targetHref);
        if (targetHref) {
            // BUG-1818: `target` naming another browsing context. `_self`/
            // `_top`/`_parent`/empty navigate the current page; a name first
            // resolves to a child frame of THIS document (HTML LS §7.3.2) — set
            // its `src` synchronously, the exact path `iframe.src =` takes, so
            // the frame scanner sees the final URL in the same turn. `_blank`
            // and names that match no frame here go to the shell (named tab /
            // new tab).
            var rawTarget = el.target;
            var target = (typeof rawTarget === 'string') ? rawTarget : '';
            var t = target.trim();
            if (t !== '' && t !== '_self' && t !== '_top' && t !== '_parent') {
                var handled = false;
                if (t !== '_blank' && typeof document !== 'undefined'
                    && typeof document.getElementsByName === 'function') {
                    var named = document.getElementsByName(t);
                    for (var i = 0; i < named.length; i++) {
                        var ftag = (named[i].tagName || '').toUpperCase();
                        if (ftag === 'IFRAME' || ftag === 'FRAME') {
                            named[i].setAttribute('src', targetHref);
                            handled = true;
                            break;
                        }
                    }
                }
                if (!handled && typeof _lumen_navigate_target === 'function') {
                    _lumen_navigate_target(targetHref, t);
                }
            } else {
                _lumen_navigate_or_fragment(targetHref, false);
            }
        }
        return;
    }
    if (tag === 'SUMMARY') {
        // HTML LS §4.11.2: the activation behaviour belongs to a summary that is
        // *the* summary for its parent details — the first summary child — and to
        // no other. The flip goes through the ordinary attribute writes so the
        // §4.11.1 change steps run: they, not this branch, own the `toggle` event
        // and the exclusive-accordion pass (BUG-851).
        var parent = _lumen_summary_details_parent(nid);
        if (parent !== -1) {
            if (_lumen_has_attr(parent, 'open')) _lumen_remove_attr(parent, 'open');
            else _lumen_set_attr(parent, 'open', '');
        }
        return;
    }
    if (tag === 'LABEL') {
        var ctrl = el.control;
        // The re-entrancy guard below keeps label → control → label finite.
        if (ctrl && typeof ctrl.click === 'function') ctrl.click();
    }
}
function _lumen_activate_submit(nid) {
    var owner = _lumen_form_owner(nid);
    if (owner === -1) return;
    _lumen_make_element(owner).requestSubmit(_lumen_make_element(nid));
}
function _lumen_activate_reset(nid) {
    var owner = _lumen_form_owner(nid);
    if (owner !== -1) _lumen_make_element(owner).reset();
}
HTMLElement.prototype.click = function() {
    var nid = _lumen_reflect_nid(this);
    if (nid === -1) return;
    _lumen_perform_click(nid);
};
// Shared body of the untrusted click() sequence (DOM §2.9): disabled check,
// re-entrancy guard, activation-target computed before dispatch, the dispatch
// itself and the post-dispatch half. Used both by the prototype method above
// and by the BUG-480 slice-6 cross-frame hook (_lumen_deliver_frame_click): a
// parent-initiated facade click() must run THE CHILD'S OWN click semantics in
// the child isolate, not a re-implementation of them.
function _lumen_perform_click(nid) {
    var tag = (_lumen_get_tag_name(nid) || '').toUpperCase();
    // HTML LS §4.10.19: a disabled form control is not activated at all — no
    // event either.
    if (_LUMEN_DISABLEABLE_TAGS[tag] === 1 && _lumen_has_attr(nid, 'disabled')) return;
    if (_lumen_click_in_progress[nid]) return;
    _lumen_click_in_progress[nid] = true;
    try {
        // DOM §2.9: the activation target is computed *before* dispatch, and
        // both halves of the sequence belong to it — the pre-click flip as much
        // as the behaviour itself (BUG-837).
        var at = _lumen_activation_target(nid);
        var pre = (at !== -1) ? _lumen_pre_click_activation(at) : null;
        var ev = new MouseEvent('click', {
            bubbles: true, cancelable: true, composed: true, isTrusted: false,
            clientX: 0, clientY: 0, screenX: 0, screenY: 0,
            button: 0, buttons: 0, detail: 1,
        });
        var notCancelled = _lumen_dispatch_rich(nid, ev);
        if (at !== -1) {
            if (notCancelled) {
                _lumen_run_activation_behavior(at, (at === nid) ? _lumen_make_element(nid) : _lumen_make_element(at));
            } else {
                _lumen_undo_pre_click_activation(at, pre);
            }
        }
    } finally {
        delete _lumen_click_in_progress[nid];
    }
}

// ── form.submit() / requestSubmit() / reset() (HTML LS §4.10.21) ─────────────
// `reset()` is entirely a document-side operation and runs here. Submission is
// not: encoding, enctype and the actual navigation live in the shell
// (`forms.rs`), so the page-initiated form goes to it through the same
// queue-and-drain shape `focus()` uses (`_lumen_request_form_submit`).
HTMLFormElement.prototype.reset = function() {
    var nid = _lumen_reflect_nid(this);
    if (nid === -1) return;
    var ev = new Event('reset', { bubbles: true, cancelable: true });
    if (!_lumen_dispatch_rich(nid, ev)) return;
    var controls = _lumen_listed_controls(nid);
    for (var i = 0; i < controls.length; i++) {
        var cn = controls[i];
        var tag = (_lumen_get_tag_name(cn) || '').toUpperCase();
        if (tag === 'SELECT') {
            var opts = _lumen_select_options(cn);
            for (var j = 0; j < opts.length; j++) delete _lumen_option_selected[opts[j]];
            delete _input_values[cn];
            continue;
        }
        if (tag !== 'INPUT' && tag !== 'TEXTAREA') continue;
        // Dropping the dirty value restores `value` to its default, which the
        // getter derives from the content attribute (or the child text).
        // The document-side store is the one layout and submission read
        // (BUG-441); `_input_values` is cleared too for controls that predate
        // the wrapper, so nothing stale survives the reset.
        _lumen_clear_dirty_value(cn);
        delete _input_values[cn];
        _lumen_clear_text_selection(cn);
        _lumen_set_indeterminate(cn, false);
        // Dropping the dirty checkedness restores `checked` to its default —
        // the `checked` content attribute (BUG-444, same shape as the dirty
        // value clear above).
        if (tag === 'INPUT') _lumen_clear_dirty_checked(cn);
    }
};
HTMLFormElement.prototype.requestSubmit = function(submitter) {
    var nid = _lumen_reflect_nid(this);
    if (nid === -1) return;
    var submitterNid = -1;
    if (submitter !== undefined && submitter !== null) {
        if (submitter.__nid__ === undefined) {
            throw new TypeError('requestSubmit: the submitter is not an element');
        }
        if (_lumen_form_owner(submitter.__nid__) !== nid) {
            throw new DOMException(
                'The submitter is not owned by this form', 'NotFoundError');
        }
        submitterNid = submitter.__nid__;
    }
    // §4.10.21.4 step 11: fire a cancelable `submit` before handing over.
    if (!_lumen_dispatch_submit_event(nid, submitterNid)) return;
    _lumen_request_form_submit(nid, submitterNid);
};
// §4.10.21.3: `submit()` skips both constraint validation and the `submit`
// event — that is the whole difference from `requestSubmit()`.
HTMLFormElement.prototype.submit = function() {
    var nid = _lumen_reflect_nid(this);
    if (nid !== -1) _lumen_request_form_submit(nid, -1);
};

// ── <selectlist> helpers (Open UI Customizable Select §3) ─────────────────────
// Returns the <listbox> child nid of a <selectlist>, or null if absent.
function _lumen_selectlist_listbox(sl_nid) {
    var kids = _lumen_get_children(sl_nid);
    for (var i = 0; i < kids.length; i++) {
        if ((_lumen_get_tag_name(kids[i]) || '').toLowerCase() === 'listbox') return kids[i];
    }
    return null;
}

// Returns an array of element objects for all <option> children of a
// <selectlist> — either direct children or inside a <listbox> child.
function _lumen_selectlist_options(sl_nid) {
    var out = [];
    var kids = _lumen_get_children(sl_nid);
    for (var i = 0; i < kids.length; i++) {
        var tag = (_lumen_get_tag_name(kids[i]) || '').toLowerCase();
        if (tag === 'option') {
            out.push(_lumen_make_element(kids[i]));
        } else if (tag === 'listbox') {
            var gkids = _lumen_get_children(kids[i]);
            for (var j = 0; j < gkids.length; j++) {
                if ((_lumen_get_tag_name(gkids[j]) || '').toLowerCase() === 'option') {
                    out.push(_lumen_make_element(gkids[j]));
                }
            }
        }
    }
    return out;
}

// ── <details> (HTML LS §4.11.1) ──────────────────────────────────────────────
// `open` *is* the element's state, so everything that can change it — the
// `<summary>` activation behaviour, `d.open = …`, `setAttribute`/`removeAttribute`
// /`toggleAttribute`, the parser's own markup and the shell's native mouse click
// — funnels through the attribute change steps below, and nothing else touches
// the attribute on its own. BUG-851: the flip used to live in two places at once
// (a `click` listener on `document`, which also dispatched `toggle`, and the
// activation behaviour), so a scripted `summary.click()` flipped `open` twice and
// landed back where it started — the handler saw `open`, the next statement saw
// the attribute gone — while a script *write* to `open` notified nobody at all.

// nid -> { oldState, newState } for a toggle task that is queued but has not run.
// HTML LS «queue a details toggle event task» reuses a pending task's `oldState`
// and removes the queued task rather than queueing a second one, so two changes
// inside one turn produce ONE event describing the whole span — which is what
// `toggleEvent.html` t2/t6/t8 assert when they expect `closed` → `closed`.
var _details_toggle_pending = {};
// nid -> true|false: the state this machinery has already accounted for. A
// `<details open>` written by the parser owes an event that nothing queued (the
// shell parses the whole document before the first script runs, so there is no
// insertion point to hook — the BUG-827 shape), and this is what tells the
// end-of-parse scan which elements it still owes one.
var _details_known_open = {};

function _lumen_is_details(nid) {
    var t = _lumen_get_tag_name(nid);
    return t !== null && t !== undefined && String(t).toLowerCase() === 'details';
}

// HTML LS §6.1 "ancestor revealing algorithm" (GAP-BEFOREMATCH срез 2): the
// remaining reveal half of `hidden="until-found"` — fires `beforematch` and
// removes `hidden` on a matched element's ancestors, and opens any enclosing
// closed `<details>`. Combined into one tree walk + one processing pass per
// whatwg/html#11457 (the two algorithms used to be separate, which could
// infinite-loop if a `beforematch` handler mutated the tree while a second
// walk was still in flight — `beforematch-infinite-loop.html`): the whole
// ancestor chain is collected FIRST, before any event fires, so a handler
// that moves nodes around cannot cause a re-walk to see them again.
//
// `_lumen_details_second_slot_parent` mirrors `_lumen_summary_details_parent`
// (just above): Lumen has no real shadow-DOM slot for `<details>`/`<summary>`
// (GAP-UASHADOWSLOT), so "ancestor is slotted into the second slot of a
// `<details>`" is approximated the same way the rest of the details
// machinery already does — "parent is `<details>` and this child is not
// *the* first-summary-child" (the sole content occupying the first slot).
// Returns the `<details>` nid, or -1.
function _lumen_details_second_slot_parent(nid) {
    var parent = _lumen_u2n(_lumen_get_parent(nid));
    if (parent === null || (_lumen_get_tag_name(parent) || '').toUpperCase() !== 'DETAILS') return -1;
    return _lumen_summary_details_parent(nid) === parent ? -1 : parent;
}

// `true` when `nid`'s `hidden` attribute is in the Hidden Until Found state
// (present, and ASCII case-insensitively equal to "until-found") — the same
// test `tristate-bool` reflection (BUG-594) exposes to script as `hidden ===
// 'until-found'`, reimplemented here in nid terms for the reveal walk below.
function _lumen_hidden_is_until_found(nid) {
    if (!_lumen_has_attr(nid, 'hidden')) return false;
    var v = _lumen_u2n(_lumen_get_attr(nid, 'hidden'));
    return v !== null && String(v).toLowerCase() === 'until-found';
}

// Called from the shell (fragment navigation / scroll-to-text-fragment) and
// from find-in-page before scrolling to a match that may live inside a
// `hidden=until-found` subtree or a closed `<details>`. Per the spec
// algorithm the walk STARTS AT `target` itself (`target` is checked exactly
// like any other ancestor, not skipped) and climbs while there is still a
// parent — so a directly `hidden=until-found` target is itself revealed,
// same as one further up the tree.
function _lumen_ancestor_revealing_algorithm(target) {
    var ancestorsToReveal = [];
    var ancestor = target;
    for (var guard = 0; guard < 1024; guard++) {
        var parent = _lumen_u2n(_lumen_get_parent(ancestor));
        if (parent === null) parent = _lumen_u2n(_lumen_get_shadow_root_host(ancestor));
        if (parent === null) break;
        if (_lumen_hidden_is_until_found(ancestor)) {
            ancestorsToReveal.push([ancestor, 'until-found']);
        }
        var detailsParent = _lumen_details_second_slot_parent(ancestor);
        if (detailsParent !== -1 && !_lumen_has_attr(detailsParent, 'open')) {
            ancestorsToReveal.push([detailsParent, 'details']);
        }
        ancestor = parent;
    }
    for (var i = 0; i < ancestorsToReveal.length; i++) {
        var pair = ancestorsToReveal[i];
        var nid = pair[0], revealType = pair[1];
        // Step 1 of the per-pair loop: abort the WHOLE algorithm (not just
        // this pair) the instant an earlier pair's event handler disconnects
        // a later one — same "collect first, mutate later" hazard the
        // combined walk above already guards the collection phase against.
        if (!_lumen_resource_is_connected(nid)) return;
        if (revealType === 'until-found') {
            if (!_lumen_hidden_is_until_found(nid)) return;
            var evt = new Event('beforematch', { bubbles: true, cancelable: false, isTrusted: true });
            _lumen_dispatch(nid, evt);
            if (!_lumen_resource_is_connected(nid)) return;
            if (!_lumen_hidden_is_until_found(nid)) return;
            _lumen_remove_attr(nid, 'hidden');
        } else {
            if (_lumen_has_attr(nid, 'open')) return;
            _lumen_set_attr(nid, 'open', ''); // fires `toggle` via the set_attr hook above.
        }
    }
}

function _lumen_details_fire_toggle(nid) {
    var rec = _details_toggle_pending[nid];
    if (!rec) return;
    delete _details_toggle_pending[nid];
    var evt = new ToggleEvent('toggle', {
        bubbles: false, cancelable: false, isTrusted: true,
        oldState: rec.oldState, newState: rec.newState
    });
    // `_lumen_dispatch` sets no target of its own (BUG-873), and a page that
    // arms one listener over several `<details>` has nothing else to tell them
    // apart — `name-attribute.html` asserts `event.target === element` on every
    // one of the four elements it watches.
    evt.target = _lumen_make_element(nid);
    _lumen_dispatch(nid, evt);
}

// HTML LS §4.11.1 «queue a details toggle event task». Written straight into
// `_lumen_timers` with `nesting: 0` rather than through `setTimeout`, for the
// reason `_ro_schedule_initial`/`_lumen_fire_hashchange` give: the §8.6 4 ms
// clamp is about timer *nesting* and must not apply to a task the engine queues
// on the page's behalf.
function _lumen_details_queue_toggle(nid, oldState, newState) {
    var pending = _details_toggle_pending[nid];
    if (pending) {
        // The queued task has not run yet, so it reports the span from where the
        // element was when it was queued to where it is now. No second task.
        pending.newState = newState;
        return;
    }
    _details_toggle_pending[nid] = { oldState: oldState, newState: newState };
    var deadline = (typeof _lumen_now_ms === 'function') ? _lumen_now_ms() : 0;
    _lumen_timers.push({
        id: _lumen_timer_seq++,
        fn: function() { _lumen_details_fire_toggle(nid); },
        deadline: deadline, interval: null, nesting: 0
    });
    if (typeof _lumen_request_wakeup === 'function') _lumen_request_wakeup(deadline);
}

// HTML LS §4.11.1.1 «ensure details exclusivity by closing the given element if
// needed»: opening a `<details name=X>` closes every *other* `<details name=X>`
// in the same tree. Each of those goes back through the change steps below, so
// they queue their own `toggle` — the spec's own shape, not a special case.
function _lumen_details_ensure_exclusivity(nid) {
    var name = _lumen_u2n(_lumen_get_attr(nid, 'name'));
    if (name === null || String(name) === '') return;
    var all;
    try { all = document.getElementsByTagName('details'); } catch (e) { return; }
    if (!all) return;
    for (var i = 0; i < all.length; i++) {
        var other = all[i];
        if (!other || other.__nid__ === undefined || other.__nid__ === nid) continue;
        if (_lumen_get_attr(other.__nid__, 'open') === undefined) continue;
        var oname = _lumen_u2n(_lumen_get_attr(other.__nid__, 'name'));
        if (oname === null || String(oname) !== String(name)) continue;
        _lumen_remove_attr(other.__nid__, 'open');
    }
}

// HTML LS §4.11.1 attribute change steps for `open`. `wasOpen`/`isOpen` are the
// *presence* of the attribute before and after the write: rewriting its value
// (`open=''` → `open='open'`) is not a state change and owes no event, which is
// what keeps `details9.open = true` on an already-open element silent.
function _lumen_details_open_changed(nid, wasOpen, isOpen) {
    wasOpen = !!wasOpen; isOpen = !!isOpen;
    _details_known_open[nid] = isOpen;
    if (wasOpen === isOpen) return;
    if (isOpen) _lumen_details_ensure_exclusivity(nid);
    _lumen_details_queue_toggle(nid, wasOpen ? 'open' : 'closed', isOpen ? 'open' : 'closed');
}

// The single point where a change to `open` becomes an event. Wrapping the two
// natives (the `_mo_notify` shape further up this file) is what makes the `open`
// property, `setAttribute`, `removeAttribute`, `toggleAttribute` and the
// `<summary>` activation behaviour one mechanism instead of five: none of them
// reaches the document without passing through here.
var _orig_set_attr_details = _lumen_set_attr;
_lumen_set_attr = function(nid, name, value) {
    if (String(name) !== 'open' || !_lumen_is_details(nid)) {
        return _orig_set_attr_details(nid, name, value);
    }
    var was = _lumen_get_attr(nid, 'open') !== undefined;
    var _ret = _orig_set_attr_details(nid, name, value);
    _lumen_details_open_changed(nid, was, true);
    return _ret;
};
var _orig_remove_attr_details = _lumen_remove_attr;
_lumen_remove_attr = function(nid, name) {
    if (String(name) !== 'open' || !_lumen_is_details(nid)) {
        _orig_remove_attr_details(nid, name);
        return;
    }
    var was = _lumen_get_attr(nid, 'open') !== undefined;
    _orig_remove_attr_details(nid, name);
    _lumen_details_open_changed(nid, was, false);
};

// BUG-968: chained onto the same `_lumen_set_attr`/`_lumen_remove_attr` wrap
// point as `open` above, so `setAttribute`, `removeAttribute`,
// `toggleAttribute` and every IDL property setter that writes through these
// two natives all reach `_lumen_script_attr_changed` the same way, instead of
// each call site needing its own copy of the check.
var _orig_set_attr_script = _lumen_set_attr;
_lumen_set_attr = function(nid, name, value) {
    var _ret = _orig_set_attr_script(nid, name, value);
    _lumen_script_attr_changed(nid, String(name), true);
    return _ret;
};
var _orig_remove_attr_script = _lumen_remove_attr;
_lumen_remove_attr = function(nid, name) {
    _orig_remove_attr_script(nid, name);
    _lumen_script_attr_changed(nid, String(name), false);
};

// The parser's half, called when parsing ends (`_lumen_apply_ready_state`), for
// the same reason `_lumen_link_hints_scan`/`_lumen_script_empty_src_scan` are:
// markup never passes through the hook above, so a `<details open>` the parser
// wrote is owed a `closed` → `open` event that nothing queued. An element a
// script has already moved carries a `_details_known_open` entry and is skipped,
// so it can never report twice.
function _lumen_details_open_scan() {
    var all;
    try { all = document.getElementsByTagName('details'); } catch (e) { return; }
    if (!all) return;
    for (var i = 0; i < all.length; i++) {
        var el = all[i];
        if (!el || el.__nid__ === undefined) continue;
        var nid = el.__nid__;
        if (_details_known_open[nid] !== undefined) continue;
        if (_lumen_get_attr(nid, 'open') === undefined) { _details_known_open[nid] = false; continue; }
        _lumen_details_open_changed(nid, false, true);
    }
}

// BUG-919: exclusivity (HTML LS §4.11.1.1) is a *connection*-time question,
// independent of whether a `toggle` is already accounted for. A `<details
// open name=x>` built detached (`createElement` + `setAttribute('open','')`)
// runs the attribute-change-steps hook immediately, while `open`/`false —
// `_lumen_details_ensure_exclusivity` only sees `document.getElementsByTagName`,
// which a detached node never appears in, so no conflict is found and the
// element is left `_details_known_open = true` before it ever had a real
// chance to conflict. Appending such an element (or a fragment full of them)
// into a live document never re-asks the question, because
// `_lumen_details_open_scan` above skips anything already in that map. This
// re-asks it for every currently-connected open `<details>`, regardless of
// that map — `_lumen_details_ensure_exclusivity` only *acts* on a genuine
// name conflict, and closing a loser runs the change steps once for it, so
// re-running this on an already-settled document is a no-op.
function _lumen_details_connected_scan() {
    var all;
    try { all = document.getElementsByTagName('details'); } catch (e) { return; }
    if (!all) return;
    for (var i = 0; i < all.length; i++) {
        var el = all[i];
        if (!el || el.__nid__ === undefined) continue;
        var nid = el.__nid__;
        if (_lumen_get_attr(nid, 'open') === undefined) continue;
        _lumen_details_ensure_exclusivity(nid);
    }
}

// Cheap pre-filter for the insertion hooks below: `<details>` is rare, and
// `_lumen_details_open_scan`/`_lumen_details_connected_scan` each walk the
// whole document, so callers only pay for that when the just-inserted
// subtree could plausibly contain one.
//
// PERF-SHIM-DOM: the scan below is the expensive half of this predicate. It used
// to be a scoped `querySelector('details')`: the selector matcher re-ran over the
// inserted subtree on every DOM epoch, and a page that builds its DOM node by
// node paid it once per insertion (measured 3.6 ms per call at 300 children under
// one parent; on `vkvideo.ru` the whole load tick sat in it). The predicate asks
// only about one tag, so it now calls the tag-only native:
//   • the node itself is checked first — a leaf that is not `<details>` cannot
//     contain one, and the native answers an empty subtree without a scan;
//   • `_lumen_subtree_has_tag` walks the arena comparing local names, no selector
//     parse and no matcher, with the same case/namespace rule as
//     `getElementsByTagName`.
function _lumen_subtree_has_details(nid) {
    if (nid === undefined || nid === null) return false;
    try {
        var tag = _lumen_get_tag_name(nid);
        if (tag !== null && tag !== undefined && String(tag).toLowerCase() === 'details') return true;
        return _lumen_subtree_has_tag(nid, 'details') === true;
    } catch (e) { return false; }
}

// Same two steps owed by every insertion path that never touches the
// attribute-write hook above: native `appendChild`/`insertBefore` (a fragment
// built detached, e.g. `details-name-exclusivity-fragment-insertion.html`)
// and `innerHTML =` (markup the native HTML parser wrote directly, e.g. the
// parser-owed `toggle` case `_lumen_details_open_scan` exists for).
var _lumen_native_append_child_details   = _lumen_append_child;
var _lumen_native_insert_before_details  = _lumen_insert_before;
var _lumen_native_set_inner_html_details = _lumen_set_inner_html;
_lumen_append_child = function(parent, child) {
    var mayHaveDetails = _lumen_subtree_has_details(child);
    _lumen_native_append_child_details(parent, child);
    if (mayHaveDetails) { _lumen_details_open_scan(); _lumen_details_connected_scan(); }
};
_lumen_insert_before = function(parent, child, reference) {
    var mayHaveDetails = _lumen_subtree_has_details(child);
    _lumen_native_insert_before_details(parent, child, reference);
    if (mayHaveDetails) { _lumen_details_open_scan(); _lumen_details_connected_scan(); }
};
_lumen_set_inner_html = function(nid, html) {
    _lumen_native_set_inner_html_details(nid, html);
    if (/<details/i.test(String(html))) {
        _lumen_details_open_scan();
        _lumen_details_connected_scan();
    }
};

// Called by the shell (`main.rs`, `FormClickAction::ToggleDetails`) after it has
// flipped `open` itself on a native mouse click. The flip stays on the shell
// side so the attribute is in the document before the relayout that follows it;
// this only runs the change steps the shell cannot run. Before BUG-851 the shell
// dispatched a bare `Event('toggle')` of its own here while the deleted document
// listener flipped the attribute a second time, so a real click on a `<summary>`
// left `<details>` exactly as it found it and fired two events about it.
function _lumen_details_native_toggled(nid, wasOpen) {
    if (!_lumen_is_details(nid)) return;
    _lumen_details_open_changed(nid, !!wasOpen, _lumen_get_attr(nid, 'open') !== undefined);
}

// ── <dialog> Escape key handler (HTML5 §4.11.7) ──────────────────────────────
// Pressing Escape closes the topmost modal dialog: fires `cancel` (cancelable);
// if not prevented, removes `open` and fires `close`.
document.addEventListener('keydown', function(evt) {
    if (evt.key !== 'Escape') return;
    while (_lumen_modal_dialog_nids.length > 0 &&
           _lumen_get_attr(_lumen_modal_dialog_nids[_lumen_modal_dialog_nids.length - 1], 'open') === undefined) {
        _lumen_modal_dialog_nids.pop();
    }
    if (_lumen_modal_dialog_nids.length === 0) return;
    var lastNid = _lumen_modal_dialog_nids[_lumen_modal_dialog_nids.length - 1];
    var cancelEvt = new Event('cancel', { bubbles: false, cancelable: true });
    var notPrevented = _lumen_dispatch(lastNid, cancelEvt);
    if (notPrevented) {
        _lumen_remove_attr(lastNid, 'open');
        _lumen_remove_attr(lastNid, 'data-lumen-modal');
        _lumen_modal_dialog_nids.pop();
        var closeEvt = new Event('close', { bubbles: false, cancelable: false });
        _lumen_dispatch(lastNid, closeEvt);
    }
});

// ── HTML Popover API (WHATWG HTML §6.12) ─────────────────────────────────────
// Top-layer emulation: position:fixed + z-index:2147483647 when open.
// Elements with [popover] are hidden by layout (is_closed_popover in box_tree.rs)
// until showPopover() sets data-lumen-popover-open. Auto-popovers close each
// other and on outside clicks; Escape closes the topmost auto-popover.

// Open auto-popovers in stack order (newest = last).
// Stack of open auto popovers (popover='' or popover='auto').
var _lumen_popover_stack = [];
// Stack of open hint popovers (popover='hint', Popover API Level 2).
// Hints live above autos but are closed when any auto closes.
var _lumen_hint_stack = [];

// Sentinel attribute written by showPopover() — read by layout's is_closed_popover.
var _LPOP_ATTR = 'data-lumen-popover-open';

// Fixed-position styles applied to open popovers (top-layer emulation).
var _LPOP_STYLE = 'position:fixed;z-index:2147483647;inset:auto;margin:auto;overflow:auto;';

// HTML LS "topmost popover ancestor": the open auto popover highest in the
// stack that contains `nid` (shadow-including) or the invoker that shows it.
// Opening a nested popover must leave its ancestors open.
function _lumen_popover_ancestor_index(nid, invokerNid) {
    for (var i = _lumen_popover_stack.length - 1; i >= 0; i--) {
        var p = _lumen_popover_stack[i];
        if (p === nid) continue;
        if (_lumen_shadow_including_ancestor(p, nid)) return i;
        if (invokerNid !== undefined && invokerNid !== null && _lumen_shadow_including_ancestor(p, invokerNid)) {
            return i;
        }
    }
    return -1;
}

function _lumen_popover_show(nid, invokerNid) {
    if (_lumen_get_attr(nid, 'popover') === undefined) {
        throw new DOMException('Element is not a popover', 'NotSupportedError');
    }
    if (_lumen_get_attr(nid, _LPOP_ATTR) !== undefined) return; // already open
    // Popover API §3.5: a popover's `beforetoggle` is cancelable, and cancelling
    // it aborts the show. It used to be dispatched with `cancelable: false`, so
    // `preventDefault()` in a handler did nothing at all (BUG-578).
    var beforeEvt = new ToggleEvent('beforetoggle', {
        bubbles: false, cancelable: true, oldState: 'closed', newState: 'open' });
    beforeEvt.target = _lumen_make_element(nid);
    if (!_lumen_dispatch(nid, beforeEvt)) return;
    // Re-check: still not open? (beforetoggle could in theory trigger re-entrant show)
    if (_lumen_get_attr(nid, _LPOP_ATTR) !== undefined) return;
    var popVal = (_lumen_get_attr(nid, 'popover') || '').toLowerCase();
    var isHint = popVal === 'hint';
    var isAuto = !isHint && popVal !== 'manual';
    if (isHint) {
        // Popover API Level 2 §3.2: showing a hint closes other hints but NOT autos.
        var hs = _lumen_hint_stack.slice();
        for (var hi = hs.length - 1; hi >= 0; hi--) { _lumen_popover_hide(hs[hi]); }
        _lumen_hint_stack.push(nid);
    } else if (isAuto) {
        // Showing an auto popover closes all hints first, then all autos.
        var hs2 = _lumen_hint_stack.slice();
        for (var hi2 = hs2.length - 1; hi2 >= 0; hi2--) { _lumen_popover_hide(hs2[hi2]); }
        var keep = _lumen_popover_ancestor_index(nid, invokerNid);
        var snap = _lumen_popover_stack.slice();
        for (var i = snap.length - 1; i > keep; i--) { _lumen_popover_hide(snap[i]); }
        _lumen_popover_stack.push(nid);
    }
    _lumen_set_attr(nid, _LPOP_ATTR, '');
    // Apply top-layer emulation via inline style (saved/restored around the forced override).
    var saved = _lumen_get_attr(nid, 'style') !== undefined ? _lumen_get_attr(nid, 'style') : '';
    _lumen_set_attr(nid, 'data-lumen-popover-saved-style', saved);
    // hints get a slightly lower z-index than auto (still above page content).
    var style = isHint ? 'position:fixed;z-index:2147483646;inset:auto;margin:auto;overflow:auto;' : _LPOP_STYLE;
    _lumen_set_attr(nid, 'style', style + (saved ? saved : ''));
    var toggleEvt = new ToggleEvent('toggle', {
        bubbles: false, cancelable: false, oldState: 'closed', newState: 'open' });
    toggleEvt.target = _lumen_make_element(nid);
    _lumen_dispatch(nid, toggleEvt);
}

function _lumen_popover_hide(nid) {
    if (_lumen_get_attr(nid, _LPOP_ATTR) === undefined) return; // already closed
    // "Hide all popovers until": auto popovers nested above this one in the
    // stack (see `_lumen_popover_ancestor_index`) close first, top-down.
    var above = _lumen_popover_stack.indexOf(nid);
    if (above >= 0) {
        var nested = _lumen_popover_stack.slice(above + 1);
        for (var ni = nested.length - 1; ni >= 0; ni--) { _lumen_popover_hide(nested[ni]); }
    }
    var beforeEvt = new ToggleEvent('beforetoggle', {
        bubbles: false, cancelable: true, oldState: 'open', newState: 'closed' });
    beforeEvt.target = _lumen_make_element(nid);
    if (!_lumen_dispatch(nid, beforeEvt)) return;
    if (_lumen_get_attr(nid, _LPOP_ATTR) === undefined) return; // closed by beforetoggle re-entry
    // Remove from whichever stack holds this popover.
    var idx = _lumen_popover_stack.indexOf(nid);
    if (idx >= 0) {
        _lumen_popover_stack.splice(idx, 1);
        // Hiding an auto popover also closes all hints above it in the stack.
        var hs3 = _lumen_hint_stack.slice();
        for (var hi3 = hs3.length - 1; hi3 >= 0; hi3--) { _lumen_popover_hide(hs3[hi3]); }
    }
    var hidx = _lumen_hint_stack.indexOf(nid);
    if (hidx >= 0) _lumen_hint_stack.splice(hidx, 1);
    _lumen_remove_attr(nid, _LPOP_ATTR);
    // Restore saved inline style (remove popover-injected portion).
    var saved = _lumen_u2n(_lumen_get_attr(nid, 'data-lumen-popover-saved-style'));
    if (saved !== null) {
        if (saved === '') { _lumen_remove_attr(nid, 'style'); }
        else { _lumen_set_attr(nid, 'style', saved); }
        _lumen_remove_attr(nid, 'data-lumen-popover-saved-style');
    }
    var toggleEvt = new ToggleEvent('toggle', {
        bubbles: false, cancelable: false, oldState: 'open', newState: 'closed' });
    toggleEvt.target = _lumen_make_element(nid);
    _lumen_dispatch(nid, toggleEvt);
    // A popover shown through interest loses that interest when it closes.
    _lumen_interest_popover_hidden(nid);
}

function _lumen_popover_toggle(nid, force) {
    var isOpen = _lumen_get_attr(nid, _LPOP_ATTR) !== undefined;
    if (force === true || (!isOpen && force === undefined)) {
        _lumen_popover_show(nid);
    } else if (force === false || (isOpen && force === undefined)) {
        _lumen_popover_hide(nid);
    }
}

// Click outside handler — close auto and hint popovers when click lands outside all of them.
// Runs in capture phase so it fires before target-specific handlers.
document.addEventListener('click', function(evt) {
    if (_lumen_popover_stack.length === 0 && _lumen_hint_stack.length === 0) return;
    // Walk from target toward root; if any open popover contains the target, bail.
    var cur = evt.target;
    while (cur && cur.__nid__ !== undefined) {
        if (_lumen_get_attr(cur.__nid__, _LPOP_ATTR) !== undefined) return;
        cur = cur.parentElement;
    }
    // Outside click — close hints first (top-down), then autos (top-down).
    var hs = _lumen_hint_stack.slice();
    for (var hi = hs.length - 1; hi >= 0; hi--) { _lumen_popover_hide(hs[hi]); }
    var snap = _lumen_popover_stack.slice();
    for (var i = snap.length - 1; i >= 0; i--) { _lumen_popover_hide(snap[i]); }
}, true);

// Escape key — close topmost hint or auto-popover (if no modal dialog takes precedence).
document.addEventListener('keydown', function(evt) {
    if (evt.key !== 'Escape') return;
    // Let dialog Escape handler take priority when a modal dialog is open.
    if (_lumen_modal_dialog_nids.length > 0) return;
    // Hints sit on top — close topmost hint first if any.
    if (_lumen_hint_stack.length > 0) {
        _lumen_popover_hide(_lumen_hint_stack[_lumen_hint_stack.length - 1]);
        return;
    }
    if (_lumen_popover_stack.length > 0) {
        _lumen_popover_hide(_lumen_popover_stack[_lumen_popover_stack.length - 1]);
    }
});

// popovertarget / popovertargetaction: button/input clicks trigger show/hide/toggle on target.
document.addEventListener('click', function(evt) {
    var el = evt.target;
    while (el && el.__nid__ !== undefined) {
        var ptId = _lumen_u2n(_lumen_get_attr(el.__nid__, 'popovertarget'));
        if (ptId !== null) {
            var targetNid = _lumen_u2n(_lumen_get_element_by_id(ptId));
            if (targetNid !== null) {
                var action = (_lumen_u2n(_lumen_get_attr(el.__nid__, 'popovertargetaction')) || 'toggle').toLowerCase();
                if (action === 'show')   { _lumen_popover_show(targetNid);              return; }
                if (action === 'hide')   { _lumen_popover_hide(targetNid);              return; }
                /* toggle */ _lumen_popover_toggle(targetNid, undefined); return;
            }
        }
        el = el.parentElement;
    }
});

// Invoker Commands API (HTML LS §4.10.9): a `<button command commandfor>`
// click fires a cancelable `command` event on the resolved target, then
// (unless preventDefault()ed) runs that command's built-in default action.
// Only `<button>` counts — `<input type=button>` never gets this behaviour
// (`invalid-element-types.html`). A button with a form owner only runs the
// command steps when its `type` CONTENT ATTRIBUTE is literally "button" —
// note this deliberately does NOT read the `.type` IDL getter above: that
// getter's own missing/invalid-value default becomes "button" once
// `command`/`commandfor` is present (so introspection and CSS see a plain
// button), but `button-type-behavior.html` pins that the classic
// missing/invalid-value default for the *activation* algorithm stays
// "submit" — a commandfor-bearing button sitting in a form with no (or an
// invalid) `type` attribute neither submits nor invokes on click; it takes an
// explicit `type=button` for either the type-reflection default switch or
// the command steps to actually run inside a form. Outside any form, the
// literal type attribute doesn't matter at all — HTML LS's actual button
// activation behavior algorithm always considers it the button candidate.
document.addEventListener('click', function(evt) {
    if (evt.defaultPrevented) return;
    var el = evt.target;
    while (el && el.__nid__ !== undefined && (_lumen_get_tag_name(el.__nid__) || '').toUpperCase() !== 'BUTTON') {
        el = el.parentElement;
    }
    if (!el || el.__nid__ === undefined) return;
    var nid = el.__nid__;
    if (_lumen_has_attr(nid, 'disabled')) return;
    if (_lumen_form_owner(nid) !== -1) {
        var literalType = (_lumen_u2n(_lumen_get_attr(nid, 'type')) || '').toLowerCase();
        if (literalType !== 'button') return;
    }
    var command = el.command;
    if (command === '') return;
    var target = el.commandForElement;
    if (!target || target.__nid__ === undefined) return;
    var isDialogCmd  = _LUMEN_DIALOG_COMMANDS[command]  === 1;
    var isPopoverCmd = _LUMEN_POPOVER_COMMANDS[command] === 1;
    // Known built-in commands only fire on a compatible target — a `<dialog>`
    // for the dialog family, any `HTMLElement` (excluding SVG/MathML) for the
    // popover family; a custom (`--foo`) command fires on any `Element`.
    if (isDialogCmd && !(target instanceof HTMLDialogElement)) return;
    if (isPopoverCmd && !(target instanceof HTMLElement)) return;
    var targetNid = target.__nid__;
    var ce = new CommandEvent('command', {
        command: command, source: el, bubbles: false, cancelable: true, composed: true, isTrusted: true,
    });
    var notCancelled = _lumen_dispatch(targetNid, ce);
    if (!notCancelled) return;
    // A `command` listener may have removed the target from the document
    // entirely (`on-popover-disconnect.html`/`on-dialog-disconnect.html`) —
    // the default action is then a no-op, same as every other DOM default
    // action that checks connectedness after an event a listener could have
    // reacted to.
    if (!_lumen_resource_is_connected(targetNid)) return;
    try {
        if (command === 'toggle-popover')      { _lumen_popover_toggle(targetNid, undefined); }
        else if (command === 'show-popover')   { _lumen_popover_show(targetNid); }
        else if (command === 'hide-popover')   { _lumen_popover_hide(targetNid); }
        else if (command === 'show-modal') {
            // No-op on an already-open dialog (modal or not) — showModal()
            // itself doesn't guard this (BUG-579's `requestClose()` neighbour
            // does check `open`, this one never grew the check).
            if (_lumen_get_attr(targetNid, 'open') === undefined) { target.showModal(); }
        } else if (command === 'close') {
            target.close.apply(target, _lumen_has_attr(nid, 'value') ? [_lumen_get_attr(nid, 'value')] : []);
        } else if (command === 'request-close') {
            target.requestClose.apply(target, _lumen_has_attr(nid, 'value') ? [_lumen_get_attr(nid, 'value')] : []);
        }
        // Custom (`--foo`) commands have no built-in default action — the
        // `command` event itself is the whole point.
    } catch (e) { _lumen_report_exception(e); }
});

// ── Interest Invokers (WHATWG HTML PR #11006, `.tentative.`, GAP-INTERESTINVOKER) ──
// `interestfor` on `<button>`/`<a href>`/`<area href>`/SVG `<a href>` is the
// hover/focus analogue of `commandfor`: pointing at or focusing the invoker for
// `interest-delay-start` fires a cancelable `interest` InterestEvent at the
// target (and opens it if it is a popover); leaving both the invoker and the
// target for `interest-delay-end` fires `loseinterest` (cancelable — a
// cancelled one keeps the interest) and closes the popover again. Escape drops
// every interest at once, newest first, with non-cancelable `loseinterest`.
// State is mirrored into `data-lumen-interest-source`/`-target` for the
// `:interest-source`/`:interest-target` pseudo-classes, the same hidden-attr
// bridge `:popover-open` uses.

// `interestForElement` — same explicit-attr-element reflection as
// `commandForElement` above, on the four interfaces of the
// `InterestInvokerElement` mixin. The SVG one is installed by `svg.rs` once
// `SVGAElement` exists.
var _LUMEN_INTEREST_FOR_EXPLICIT = new WeakMap();
function _lumen_install_interest_for(proto, iface) {
    Object.defineProperty(proto, 'interestForElement', {
        get: function() {
            if (this === proto || !proto.isPrototypeOf(this)) throw new TypeError('Illegal invocation');
            var n = _lumen_reflect_nid(this);
            if (n === -1) return null;
            // Setting the content attribute afterwards clears the explicitly
            // set element - the setter leaves the attribute at "".
            if (_LUMEN_INTEREST_FOR_EXPLICIT.has(this) && _lumen_get_attr(n, 'interestfor') !== '') {
                _LUMEN_INTEREST_FOR_EXPLICIT.delete(this);
            }
            if (_LUMEN_INTEREST_FOR_EXPLICIT.has(this)) {
                var explicit = _LUMEN_INTEREST_FOR_EXPLICIT.get(this);
                if (explicit === null || explicit.__nid__ === undefined) return null;
                return _lumen_command_target_reachable(n, explicit.__nid__) ? explicit : null;
            }
            var idStr = _lumen_u2n(_lumen_get_attr(n, 'interestfor'));
            if (idStr === null || idStr === '') return null;
            var targetNid = _lumen_u2n(_lumen_get_element_by_id(String(idStr)));
            return targetNid === null ? null : _lumen_make_element(targetNid);
        },
        set: function(v) {
            if (this === proto || !proto.isPrototypeOf(this)) throw new TypeError('Illegal invocation');
            var n = _lumen_reflect_nid(this);
            if (n === -1) return;
            if (v !== null && !(v && typeof v === 'object' && v.__nid__ !== undefined && v.nodeType === 1)) {
                throw new TypeError("Failed to set the 'interestForElement' property on '" + iface + "': "
                    + "the provided value is not of type 'Element'.");
            }
            _LUMEN_INTEREST_FOR_EXPLICIT.set(this, v);
            _lumen_set_attr(n, 'interestfor', '');
        },
        enumerable: true, configurable: true,
    });
    // Named like WebIDL attribute accessors (`get interestForElement`).
    var d = Object.getOwnPropertyDescriptor(proto, 'interestForElement');
    Object.defineProperty(d.get, 'name', { value: 'get interestForElement' });
    Object.defineProperty(d.set, 'name', { value: 'set interestForElement' });
}
_lumen_install_interest_for(HTMLAnchorElement.prototype, 'HTMLAnchorElement');
_lumen_install_interest_for(HTMLAreaElement.prototype, 'HTMLAreaElement');
_lumen_install_interest_for(HTMLButtonElement.prototype, 'HTMLButtonElement');

var _LUMEN_INTEREST_SOURCE_ATTR = 'data-lumen-interest-source';
var _LUMEN_INTEREST_TARGET_ATTR = 'data-lumen-interest-target';
// `normal` delays — Chromium's defaults for the two properties.
var _LUMEN_INTEREST_NORMAL_START_MS = 500;
var _LUMEN_INTEREST_NORMAL_END_MS = 250;

// One record per invoker with pending or shown interest:
// { inv, tgt, shown, seq, showTimer, hideTimer, vetoed }. `vetoed` marks a
// shown interest whose `loseinterest` was cancelled while disengaged — it
// stays until the pointer/focus comes back, instead of re-firing forever.
var _lumen_interest_states = [];
var _lumen_interest_seq = 0;
var _lumen_interest_hover_nid = -1;

function _lumen_interest_state_for(inv) {
    for (var i = 0; i < _lumen_interest_states.length; i++) {
        if (_lumen_interest_states[i].inv === inv) return _lumen_interest_states[i];
    }
    return null;
}

function _lumen_interest_drop_state(st) {
    if (st.showTimer !== null) { clearTimeout(st.showTimer); st.showTimer = null; }
    if (st.hideTimer !== null) { clearTimeout(st.hideTimer); st.hideTimer = null; }
    var i = _lumen_interest_states.indexOf(st);
    if (i >= 0) _lumen_interest_states.splice(i, 1);
}

// The element types that can carry interest — `interestfor` on anything else
// (a `<div>`, `<input type=button>`) is inert (`interestfor-input-invalid`).
function _lumen_interest_is_invoker(nid) {
    var el = _lumen_make_element(nid);
    if (!el || el.nodeType !== 1) return false;
    if (_lumen_get_attr(nid, 'interestfor') === undefined && !_LUMEN_INTEREST_FOR_EXPLICIT.has(el)) return false;
    var local = String(el.localName || '').toLowerCase();
    if (el.namespaceURI === 'http://www.w3.org/2000/svg') {
        return local === 'a' && (_lumen_has_attr(nid, 'href') || _lumen_has_attr(nid, 'xlink:href'));
    }
    if (local === 'button') return !_lumen_has_attr(nid, 'disabled');
    if (local === 'a' || local === 'area') return _lumen_has_attr(nid, 'href');
    return false;
}

// The nearest shadow-including inclusive ancestor of `nid` that is an
// interest invoker with a resolvable target, or -1.
function _lumen_interest_invoker_for(nid) {
    var cur = nid, guard = 0;
    while (cur !== null && cur !== undefined && cur !== -1 && guard++ < 1024) {
        if (_lumen_interest_is_invoker(cur)) {
            var t = _lumen_make_element(cur).interestForElement;
            if (t && t.__nid__ !== undefined && _lumen_resource_is_connected(t.__nid__)) return cur;
        }
        var p = _lumen_u2n(_lumen_get_parent(cur));
        cur = p !== null ? p : _lumen_u2n(_lumen_get_shadow_root_host(cur));
    }
    return -1;
}

function _lumen_interest_inside(nid, anc) {
    return nid !== -1 && nid !== null && nid !== undefined && _lumen_shadow_including_ancestor(anc, nid);
}

// Is the pointer or focus on the invoker or its target (or inside either)?
function _lumen_interest_directly_engaged(st) {
    var h = _lumen_interest_hover_nid, f = _lumen_last_focused_nid;
    return _lumen_interest_inside(h, st.inv) || _lumen_interest_inside(h, st.tgt)
        || _lumen_interest_inside(f, st.inv) || _lumen_interest_inside(f, st.tgt);
}

// The shown interests to keep: the directly engaged ones, plus - to a fixed
// point - every interest whose target contains the invoker of one already
// kept, so moving into a nested invoker's target keeps the whole chain alive
// (`interestfor-invoker-descendants`).
function _lumen_interest_engaged_set() {
    var shown = _lumen_interest_states.filter(function(st) { return st.shown; });
    var kept = shown.filter(_lumen_interest_directly_engaged);
    var changed = true;
    while (changed) {
        changed = false;
        for (var i = 0; i < shown.length; i++) {
            var st = shown[i];
            if (kept.indexOf(st) >= 0) continue;
            for (var j = 0; j < kept.length; j++) {
                if (_lumen_interest_inside(kept[j].inv, st.tgt)) { kept.push(st); changed = true; break; }
            }
        }
    }
    return kept;
}

// `interest-delay-start`/`-end` of the invoker in ms — `normal` maps to the
// UA default.
function _lumen_interest_delay_ms(inv, start) {
    var v = 'normal';
    try {
        var cs = getComputedStyle(_lumen_make_element(inv));
        v = String(cs.getPropertyValue(start ? 'interest-delay-start' : 'interest-delay-end') || 'normal').trim();
    } catch (e) { v = 'normal'; }
    var m = /^([0-9]*\.?[0-9]+(?:e[+-]?[0-9]+)?)(ms|s)$/i.exec(v);
    if (!m) return start ? _LUMEN_INTEREST_NORMAL_START_MS : _LUMEN_INTEREST_NORMAL_END_MS;
    var n = parseFloat(m[1]);
    return m[2].toLowerCase() === 's' ? n * 1000 : n;
}

function _lumen_interest_fire(type, st, cancelable) {
    var ev = new InterestEvent(type, {
        source: _lumen_make_element(st.inv), bubbles: false, cancelable: cancelable,
        composed: true, isTrusted: true,
    });
    return _lumen_dispatch(st.tgt, ev);
}

function _lumen_interest_gain(st) {
    st.showTimer = null;
    var ok = _lumen_resource_is_connected(st.inv) && _lumen_interest_is_invoker(st.inv);
    var t = ok ? _lumen_make_element(st.inv).interestForElement : null;
    if (!t || t.__nid__ !== st.tgt || !_lumen_resource_is_connected(st.tgt)) {
        _lumen_interest_drop_state(st);
        return;
    }
    if (!_lumen_interest_fire('interest', st, true)) { _lumen_interest_drop_state(st); return; }
    if (_lumen_interest_states.indexOf(st) < 0) return; // a listener reset the state
    st.shown = true;
    st.seq = ++_lumen_interest_seq;
    _lumen_set_attr(st.inv, _LUMEN_INTEREST_SOURCE_ATTR, '');
    _lumen_set_attr(st.tgt, _LUMEN_INTEREST_TARGET_ATTR, '');
    if (_lumen_get_attr(st.tgt, 'popover') !== undefined && _lumen_get_attr(st.tgt, _LPOP_ATTR) === undefined) {
        try { _lumen_popover_show(st.tgt, st.inv); } catch (e) { _lumen_report_exception(e); }
    }
    _lumen_interest_reevaluate();
}

// Runs the lose-interest steps; returns false when a cancelable
// `loseinterest` was cancelled (the interest then stays).
function _lumen_interest_lose(st, cancelable) {
    if (st.hideTimer !== null) { clearTimeout(st.hideTimer); st.hideTimer = null; }
    if (!_lumen_interest_fire('loseinterest', st, cancelable) && cancelable) {
        st.vetoed = true;
        return false;
    }
    _lumen_interest_drop_state(st);
    _lumen_remove_attr(st.inv, _LUMEN_INTEREST_SOURCE_ATTR);
    var targetStillShown = _lumen_interest_states.some(function(o) { return o.shown && o.tgt === st.tgt; });
    if (!targetStillShown) {
        _lumen_remove_attr(st.tgt, _LUMEN_INTEREST_TARGET_ATTR);
        if (_lumen_get_attr(st.tgt, _LPOP_ATTR) !== undefined) {
            try { _lumen_popover_hide(st.tgt); } catch (e) { _lumen_report_exception(e); }
        }
    }
    return true;
}

// Re-derives every timer from the current hover and focus nodes. Hide
// decisions go first so that moving from one invoker to another fires the
// old target's `loseinterest` before the new target's `interest` when both
// delays are equal (`interestfor-keyboard-behavior`).
function _lumen_interest_reevaluate() {
    var h = _lumen_interest_hover_nid, f = _lumen_last_focused_nid;
    var engaged = _lumen_interest_engaged_set();
    _lumen_interest_states.slice().forEach(function(st) {
        if (st.shown) {
            if (engaged.indexOf(st) >= 0) {
                st.vetoed = false;
                if (st.hideTimer !== null) { clearTimeout(st.hideTimer); st.hideTimer = null; }
            } else if (st.hideTimer === null && !st.vetoed) {
                st.hideTimer = setTimeout(function() {
                    st.hideTimer = null;
                    if (_lumen_interest_states.indexOf(st) >= 0) _lumen_interest_lose(st, true);
                }, _lumen_interest_delay_ms(st.inv, false));
            }
        } else if (!_lumen_interest_inside(h, st.inv) && !_lumen_interest_inside(f, st.inv)) {
            _lumen_interest_drop_state(st);
        }
    });
    [h, f].forEach(function(n) {
        if (n === -1 || n === null || n === undefined) return;
        var inv = _lumen_interest_invoker_for(n);
        if (inv === -1 || _lumen_interest_state_for(inv) !== null) return;
        var st = {
            inv: inv, tgt: _lumen_make_element(inv).interestForElement.__nid__,
            shown: false, seq: 0, showTimer: null, hideTimer: null, vetoed: false,
        };
        _lumen_interest_states.push(st);
        st.showTimer = setTimeout(function() { _lumen_interest_gain(st); },
            _lumen_interest_delay_ms(inv, true));
    });
}

// Called by `_lumen_focus_update` after every focus change.
function _lumen_interest_note_focus() {
    if (_lumen_interest_states === undefined) return; // shim still loading
    if (_lumen_interest_states.length === 0 && _lumen_last_focused_nid === -1) return;
    _lumen_interest_reevaluate();
}

// Called by `_lumen_popover_hide`: a target popover closed by anything other
// than the lose-interest steps themselves loses interest right away, no delay.
function _lumen_interest_popover_hidden(nid) {
    if (_lumen_interest_states === undefined) return; // shim still loading
    _lumen_interest_states.slice().reverse().forEach(function(st) {
        if (st.shown && st.tgt === nid && _lumen_interest_states.indexOf(st) >= 0) {
            _lumen_interest_lose(st, true);
        }
    });
}

document.addEventListener('mouseover', function(evt) {
    var n = (evt._path && evt._path.length > 0) ? evt._path[0] : (evt.target && evt.target.__nid__);
    _lumen_interest_hover_nid = (n === undefined || n === null) ? -1 : n;
    _lumen_interest_reevaluate();
}, true);

document.addEventListener('keydown', function(evt) {
    if (evt.key !== 'Escape' || _lumen_interest_states.length === 0) return;
    var shown = _lumen_interest_states.filter(function(st) { return st.shown; });
    _lumen_interest_states.filter(function(st) { return !st.shown; }).forEach(_lumen_interest_drop_state);
    shown.sort(function(a, b) { return b.seq - a.seq; });
    shown.forEach(function(st) {
        if (_lumen_interest_states.indexOf(st) >= 0) _lumen_interest_lose(st, false);
    });
}, true);

// ── Fullscreen API helpers ────────────────────────────────────────────────────
// WHATWG Fullscreen §4.3 — the error preconditions of requestFullscreen(),
// evaluated in spec order. Returns null when the request may proceed, or a short
// reason for the TypeError otherwise (BUG-390).
var _LUMEN_FS_NS_HTML   = 'http://www.w3.org/1999/xhtml';
var _LUMEN_FS_NS_SVG    = 'http://www.w3.org/2000/svg';
var _LUMEN_FS_NS_MATHML = 'http://www.w3.org/1998/Math/MathML';

function _lumen_fs_request_error(nid, el) {
    // This is connected: a detached element can never be shown.
    if (!_lumen_resource_is_connected(nid)) return 'element is not connected';
    // This is an HTML element, or an svg / math element.
    var ns = el.namespaceURI;
    var local = String(el.localName || '').toLowerCase();
    if (ns && ns !== _LUMEN_FS_NS_HTML
        && !(ns === _LUMEN_FS_NS_SVG && local === 'svg')
        && !(ns === _LUMEN_FS_NS_MATHML && local === 'math')) {
        return 'element is neither an HTML element nor svg / math';
    }
    // This node document is fullscreen enabled.
    if (!document.fullscreenEnabled) return 'the document is not fullscreen enabled';
    // This popover visibility state is hidden: a showing popover and the
    // fullscreen element are competing occupants of the top layer.
    if (_lumen_get_attr(nid, _LPOP_ATTR) !== undefined) return 'element is a showing popover';
    // Transient activation, or the algorithm is triggered by user generated
    // orchestration. navigator.userActivation is the engine single answer to
    // that question (the FSA and local-font gates read the same property;
    // GAP-USERACT, BUG-758/BUG-751 — fixed, real transient-activation clock).
    var activation = (typeof navigator !== 'undefined') ? navigator.userActivation : undefined;
    if (activation && activation.isActive === false) return 'no transient user activation';
    // Fullscreen §4.3 — consume user activation once the check passes.
    if (typeof _lumen_consume_user_activation === 'function') _lumen_consume_user_activation();
    return null;
}

// WHATWG Fullscreen §4.3 error path: fire fullscreenerror for a request that
// failed the checks above. The event targets the element and bubbles, so a
// document-level listener sees it with target still pointing at the element; a
// disconnected element has no ancestor chain to bubble along, so the event goes
// straight to the document instead. document.onfullscreenerror is a plain
// property of the document object rather than a per-nid entry in
// _lumen_on_handlers, so neither dispatch path invokes it - call it here.
function _lumen_fire_fullscreen_error(nid) {
    var evt = new Event('fullscreenerror', { bubbles: true, cancelable: false, composed: true });
    if (nid !== null && nid !== undefined && _lumen_resource_is_connected(nid)) {
        _lumen_dispatch_rich(nid, evt);
    } else {
        evt.target = document;
        evt.currentTarget = document;
        document.dispatchEvent(evt);
    }
    if (typeof document.onfullscreenerror === 'function') {
        try { document.onfullscreenerror.call(document, evt); } catch (e) { _lumen_report_exception(e); }
    }
}

// ── Pointer Lock API helpers ──────────────────────────────────────────────────
// Pointer Lock 2.0 §requestPointerLock — the error preconditions, in spec order.
// Returns null when the request may proceed, or [DOMException name, reason]
// (BUG-655).
function _lumen_ptr_lock_request_error(nid) {
    // Step 2: this's shadow-including root must be the active document.
    if (!_lumen_resource_is_connected(nid)) return ['WrongDocumentError', 'element is not connected'];
    // Step 4: transient activation, unless the document previously released a
    // lock with exitPointerLock(). navigator.userActivation is the engine's
    // single answer (GAP-USERACT); pointer lock does not consume activation.
    var activation = (typeof navigator !== 'undefined') ? navigator.userActivation : undefined;
    if (activation && activation.isActive === false && !_ptr_lock_released_by_exit) {
        return ['NotAllowedError', 'no transient user activation'];
    }
    return null;
}

// Pointer Lock 2.0 §requestPointerLock error path: pointerlockerror is fired at
// the element's node document, not the element. document.dispatchEvent already
// runs document.onpointerlockerror — no explicit call, unlike
// _lumen_fire_fullscreen_error (its element-targeted path does not reach it).
function _lumen_fire_pointer_lock_error() {
    document.dispatchEvent(new Event('pointerlockerror', { bubbles: true, cancelable: false }));
}

// Called by the shell (via eval_js) when fullscreen is exited externally, e.g.
// the user pressed Escape or the OS window manager exited fullscreen mode.
// This keeps JS state consistent with reality — _fs_nid → -1, fires events.
function _lumen_notify_fullscreen_exit() {
    if (_fs_nid !== -1) {
        var old = _fs_nid;
        _lumen_remove_attr(_fs_nid, _FS_ATTR);
        _fs_nid = -1;
        var prev = _lumen_make_element(old);
        if (prev) { prev.dispatchEvent(new Event('fullscreenchange', { bubbles: true })); }
        document.dispatchEvent(new Event('fullscreenchange'));
    }
}

// Called by the shell (via eval_js) when fullscreen is entered externally —
// BUG-1719: the UA media-controls button never runs requestFullscreen(), so
// the promise path (which sets _fs_nid and the :fullscreen sentinel) did not
// execute. Same state side as requestFullscreen §4.3: exit the previous
// element when it differs, set the sentinel, fire fullscreenchange on the
// element and the document.
function _lumen_notify_fullscreen_enter(nid) {
    if (_fs_nid === nid) { return; }
    if (_fs_nid !== -1) {
        _lumen_remove_attr(_fs_nid, _FS_ATTR);
        var prev = _lumen_make_element(_fs_nid);
        if (prev) { prev.dispatchEvent(new Event('fullscreenchange', { bubbles: true })); }
    }
    _fs_nid = nid;
    _lumen_set_attr(nid, _FS_ATTR, '');
    var el = _lumen_make_element(nid);
    if (el) { el.dispatchEvent(new Event('fullscreenchange', { bubbles: true })); }
    document.dispatchEvent(new Event('fullscreenchange'));
}

// ── Web Animations API Level 1 (W3C Web Animations §3) ─────────────────────
// Pure JS implementation; ticks via a shared requestAnimationFrame loop.
// P4 wires CSS animation-* properties separately; P2 handles compositor offload.
//
// External API surface (called by _lumen_make_element and document object):
//   _wa_element_animate(target, keyframes, options) → Animation
//   _wa_get_animations_for(target) → Animation[]
//   _wa_doc_get_animations() → Animation[]
//   _wa_doc_timeline — DocumentTimeline singleton

// Current animation timeline time — updated at the start of every RAF tick.
var _wa_current_time = 0;
// Live registry of all non-idle Animation instances.
var _wa_animations = [];
var _wa_pending_events = [];

// AnimationPlaybackEvent (W3C Web Animations §4.4.3) — fired on finish/cancel.
function AnimationPlaybackEvent(type, init) {
    Event.call(this, type, { bubbles: false, cancelable: false });
    this.currentTime  = (init && init.currentTime  != null) ? init.currentTime  : null;
    this.timelineTime = (init && init.timelineTime != null) ? init.timelineTime : null;
}
AnimationPlaybackEvent.prototype = Object.create(Event.prototype);
AnimationPlaybackEvent.prototype.constructor = AnimationPlaybackEvent;

// DocumentTimeline — wraps the document's global animation timeline.
function DocumentTimeline(options) {
    this._originTime = (options && options.originTime != null) ? +options.originTime : 0;
}
Object.defineProperty(DocumentTimeline.prototype, 'currentTime', {
    // The time of the last frame; before the first one, the clock — a document timeline is
    // active from the start and a script reads a number (Web Animations §4.1).
    get: function() { return (_wa_current_time > 0 ? _wa_current_time : _wa_gap_tr_clock()) - this._originTime; },
    configurable: true,
});

// Singleton document timeline — shared across all animations on the page.
var _wa_doc_timeline = new DocumentTimeline();

// Normalize the keyframes argument into a sorted array of
// { offset, easing, composite, <prop>: <value> } objects.
function _wa_normalize_keyframes(keyframes) {
    if (!keyframes) return [];
    var result = [];
    if (Array.isArray(keyframes)) {
        var n = keyframes.length;
        for (var i = 0; i < n; i++) {
            var src = keyframes[i] || {};
            var kf = {};
            kf.offset = (src.offset != null) ? +src.offset : (n <= 1 ? 1 : i / (n - 1));
            kf.easing = src.easing || 'linear';
            kf.composite = src.composite || 'auto';
            for (var p in src) {
                if (p !== 'offset' && p !== 'easing' && p !== 'composite') kf[p] = src[p];
            }
            result.push(kf);
        }
    } else {
        // Property-indexed form: { opacity: [0, 1], transform: ['none', 'rotate(90deg)'] }
        var offsets = Array.isArray(keyframes.offset) ? keyframes.offset : null;
        var len = 0;
        var propNames = [], lists = {};
        for (var pp in keyframes) {
            if (pp === 'offset' || pp === 'easing' || pp === 'composite') continue;
            // WebIDL `(DOMString or sequence<DOMString>)`: a lone value is a one-item list (BUG-1505).
            var lone = keyframes[pp];
            if (typeof lone === 'string' || typeof lone === 'number') lone = [lone];
            if (Array.isArray(lone)) {
                lists[pp] = lone;
                if (lone.length > len) len = lone.length;
                propNames.push(pp);
            }
        }
        for (var j = 0; j < len; j++) {
            var kf2 = {};
            kf2.offset = (offsets && offsets[j] != null) ? +offsets[j] : (len <= 1 ? 1 : j / (len - 1));
            kf2.easing = (Array.isArray(keyframes.easing) ? keyframes.easing[j] : keyframes.easing) || 'linear';
            kf2.composite = (Array.isArray(keyframes.composite) ? keyframes.composite[j] : keyframes.composite) || 'auto';
            for (var k = 0; k < propNames.length; k++) {
                var arr = lists[propNames[k]];
                kf2[propNames[k]] = arr[j];
            }
            result.push(kf2);
        }
    }
    result.sort(function(a, b) { return a.offset - b.offset; });
    return result;
}

// Easing functions: linear / ease / ease-in / ease-out / ease-in-out.
function _wa_ease(t, easing) {
    if (!easing || easing === 'linear') return t;
    if (easing === 'ease')        easing = 'cubic-bezier(0.25,0.1,0.25,1)';
    else if (easing === 'ease-in')     easing = 'cubic-bezier(0.42,0,1,1)';
    else if (easing === 'ease-out')    easing = 'cubic-bezier(0,0,0.58,1)';
    else if (easing === 'ease-in-out') easing = 'cubic-bezier(0.42,0,0.58,1)';
    if (easing === 'step-start') return t > 0 ? 1 : 0;
    if (easing === 'step-end')   return t >= 1 ? 1 : 0;
    // CSS Easing L1 §2.3 steps(<n>[, <jump-term>]).
    var sm = easing.match(/^steps\(\s*(\d+)\s*(?:,\s*(jump-start|jump-end|jump-none|jump-both|start|end)\s*)?\)$/);
    if (sm) {
        var n = +sm[1], pos = sm[2] || 'end';
        if (pos === 'start') pos = 'jump-start'; else if (pos === 'end') pos = 'jump-end';
        var stepsN = (pos === 'jump-none') ? n - 1 : (pos === 'jump-both' ? n + 1 : n);
        var cur = Math.floor(t * n);
        if (pos === 'jump-start' || pos === 'jump-both') cur += 1;
        if (t >= 0 && cur < 0) cur = 0;
        if (t <= 1 && cur > stepsN) cur = stepsN;
        return stepsN <= 0 ? 0 : cur / stepsN;
    }
    // cubic-bezier(p1x, p1y, p2x, p2y) — approximate with de Casteljau.
    var m = easing.match(/^cubic-bezier\(([^,]+),([^,]+),([^,]+),([^)]+)\)$/);
    if (m) {
        var p1x = +m[1], p1y = +m[2], p2x = +m[3], p2y = +m[4];
        if (t < 0 || t > 1) {
            // CSS Easing L1 §2.2: outside [0,1] a cubic-bezier extrapolates
            // along the tangent of the nearest end; a curve whose control
            // points lie on the diagonal is linear-equivalent and keeps slope 1.
            if (p1x === p1y && p2x === p2y) return t;
            var slope = 0;
            if (t < 0) {
                if (p1x > 0) slope = p1y / p1x;
                else if (p1y === 0 && p2x > 0) slope = p2y / p2x;
                return t * slope;
            }
            if (p2x < 1) slope = (1 - p2y) / (1 - p2x);
            else if (p2y === 1 && p1x < 1) slope = (1 - p1y) / (1 - p1x);
            return 1 + (t - 1) * slope;
        }
        // Newton's method to find t_css for x == t, bisection fallback.
        var cx = 3*p1x, bx = 3*(p2x-p1x)-cx, ax = 1-cx-bx;
        var u = t, solved = false;
        for (var iter = 0; iter < 16; iter++) {
            var x = ((ax*u+bx)*u+cx)*u - t;
            if (Math.abs(x) < 1e-12) { solved = true; break; }
            var dx = (3*ax*u+2*bx)*u+cx;
            if (Math.abs(dx) < 1e-8) break;
            u -= x / dx;
        }
        if (!solved) {
            var lo = 0, hi = 1;
            u = t;
            for (var k = 0; k < 60; k++) {
                var xv = ((ax*u+bx)*u+cx)*u;
                if (Math.abs(xv - t) < 1e-12) break;
                if (xv < t) lo = u; else hi = u;
                u = (lo + hi) / 2;
            }
        }
        var cy = 3*p1y, by = 3*(p2y-p1y)-cy, ay = 1-cy-by;
        return ((ay*u+by)*u+cy)*u;
    }
    return t;
}

// Parse a CSS color string to [r, g, b, a] (0-255).
function _wa_parse_color(str) {
    str = String(str).trim();
    var m;
    if ((m = str.match(/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([\d.]+))?\s*\)$/))) {
        return [+m[1], +m[2], +m[3], m[4] != null ? Math.round(+m[4]*255) : 255];
    }
    if (str.charAt(0) === '#') {
        var h = str.slice(1);
        if (h.length === 3)  h = h[0]+h[0]+h[1]+h[1]+h[2]+h[2];
        if (h.length === 6)  h += 'ff';
        if (h.length === 8)  return [parseInt(h.slice(0,2),16),parseInt(h.slice(2,4),16),parseInt(h.slice(4,6),16),parseInt(h.slice(6,8),16)];
    }
    return null;
}

// CSS Color 4 deprecated system colors → sRGB. UA-defined in principle;
// these are the long-standing Windows-classic values every engine ships.
var _LUMEN_SYSTEM_COLORS = {
    'activeborder': [180,180,180], 'activecaption': [153,180,209],
    'appworkspace': [171,171,171], 'background': [192,192,192],
    'buttonface': [240,240,240], 'buttonhighlight': [255,255,255],
    'buttonshadow': [160,160,160], 'buttontext': [0,0,0],
    'captiontext': [0,0,0], 'graytext': [109,109,109],
    'highlight': [51,153,255], 'highlighttext': [255,255,255],
    'inactiveborder': [244,247,252], 'inactivecaption': [191,205,219],
    'inactivecaptiontext': [67,110,138], 'infobackground': [255,255,225],
    'infotext': [0,0,0], 'menu': [240,240,240], 'menutext': [0,0,0],
    'scrollbar': [200,200,200], 'threeddarkshadow': [128,128,128],
    'threedface': [240,240,240], 'threedhighlight': [255,255,255],
    'threedlightshadow': [227,227,227], 'threedshadow': [160,160,160],
    'window': [255,255,255], 'windowframe': [100,100,100],
    'windowtext': [0,0,0],
    // CSS Color 4 §system-colors (non-deprecated): canvas-like defaults.
    'canvas': [255,255,255], 'canvastext': [0,0,0],
    'linktext': [0,0,238], 'visitedtext': [85,26,139],
    'activetext': [255,0,0], 'buttonborder': [128,128,128],
    'field': [255,255,255], 'fieldtext': [0,0,0],
};

// `_wa_parse_color` plus the colour forms only the engine's own parser knows
// (named colours, `hsl()`, ...): the engine answers them as `rgb()`/`rgba()` text.
function _wa_color_rgba(s) {
    var c = _wa_parse_color(s);
    if (c) return c;
    if (typeof _lumen_css_color_rgba === 'function') {
        try {
            var k = _lumen_css_color_rgba(String(s));
            if (k) return _wa_parse_color(k);
        } catch (e) {}
    }
    var sys = _LUMEN_SYSTEM_COLORS[String(s).trim().toLowerCase()];
    return sys ? [sys[0], sys[1], sys[2], 255] : null;
}

// Lerp a CSS color.
function _wa_lerp_color(a, b, t) {
    var ca = _wa_color_rgba(a), cb = _wa_color_rgba(b);
    if (!ca || !cb) return t < 0.5 ? a : b;
    function lr(x, y) { return Math.max(0, Math.min(255, Math.round(x + (y-x)*t))); }
    var al = lr(ca[3], cb[3]);
    if (al === 255) return 'rgb('+lr(ca[0],cb[0])+','+lr(ca[1],cb[1])+','+lr(ca[2],cb[2])+')';
    return 'rgba('+lr(ca[0],cb[0])+','+lr(ca[1],cb[1])+','+lr(ca[2],cb[2])+','+(al/255).toFixed(4)+')';
}

// Lerp a single CSS scalar+unit value (e.g. '100px', '0.5').
// Absolute units of one dimension → factor to the canonical unit (s, px, deg).
var _wa_unit_scale = {
    s: ['s', 1], ms: ['s', 0.001],
    px: ['px', 1], in: ['px', 96], cm: ['px', 96 / 2.54], mm: ['px', 96 / 25.4],
    q: ['px', 96 / 101.6], pt: ['px', 96 / 72], pc: ['px', 16],
    deg: ['deg', 1], grad: ['deg', 0.9], rad: ['deg', 180 / Math.PI], turn: ['deg', 360]
};

function _wa_lerp_scalar(a, b, t) {
    var na = parseFloat(a), nb = parseFloat(b);
    if (isNaN(na) || isNaN(nb)) return t < 0.5 ? a : b;
    var ua = _wa_unit(a).toLowerCase(), ub = _wa_unit(b).toLowerCase();
    // A bare `0` is a length; any other number is not mixable with a unit (`tab-size: 1` vs
    // `10px`, `line-height: 1.5` vs `20px`) and flips.
    if (ua === ub || (!ua && na === 0) || (!ub && nb === 0)) {
        return (na + (nb - na) * t) + (_wa_unit(a) || _wa_unit(b));
    }
    var sa = _wa_unit_scale[ua], sb = _wa_unit_scale[ub];
    // Different units of one dimension mix in the canonical unit; anything
    // else (px vs %, s vs px) is not interpolable and flips discretely.
    if (!sa || !sb || sa[0] !== sb[0]) return t < 0.5 ? a : b;
    na *= sa[1]; nb *= sb[1];
    return +((na + (nb - na) * t).toFixed(6)) + sa[0];
}

// CSS color-like property names.
var _wa_color_props = {
    color:1, backgroundColor:1, borderColor:1, outlineColor:1,
    borderTopColor:1, borderRightColor:1, borderBottomColor:1, borderLeftColor:1,
    textDecorationColor:1, fill:1, stroke:1
};

// Parse a transform function string: 'rotate(90deg)' → {name:'rotate', args:['90deg']}.
function _wa_parse_tfn(s) {
    var m = s.match(/^(\w+)\(([^)]*)\)$/);
    return m ? { name: m[1], args: m[2].split(',').map(function(a){ return a.trim(); }) } : null;
}

// Lerp two transform strings using matched-pair lerp when possible.
function _wa_lerp_transform(from, to, t) {
    if (from === to) return from;
    if (from === 'none' && to === 'none') return 'none';
    if (from === 'none') return to;
    if (to === 'none') return from;
    var fns_a = from.match(/\w+\([^)]*\)/g) || [];
    var fns_b = to.match(/\w+\([^)]*\)/g) || [];
    if (fns_a.length !== fns_b.length) return t < 0.5 ? from : to;
    var out = [];
    for (var i = 0; i < fns_a.length; i++) {
        var fa = _wa_parse_tfn(fns_a[i]), fb = _wa_parse_tfn(fns_b[i]);
        if (!fa || !fb || fa.name !== fb.name) return t < 0.5 ? from : to;
        var args = [];
        for (var j = 0; j < fa.args.length; j++) args.push(_wa_lerp_scalar(fa.args[j], fb.args[j], t));
        out.push(fa.name + '(' + args.join(', ') + ')');
    }
    return out.join(' ');
}

// CSS Color HDR L1 §2 `dynamic-range-limit` — weighted-mix lerp mirroring
// `DynamicRangeLimit::interpolate` (BUG-508, style/values/dynamic_range_limit.rs):
// parse each side to `[standard, constrained, no-limit]` fractions, lerp
// componentwise, serialize back to canonical text. Only flat (possibly
// multi-component) `dynamic-range-limit-mix()`/bare-keyword forms are
// expected here — this runs on already-specified keyframe values, not
// arbitrary author `calc()`/nested input, so no `calc()` support is needed.
// NOT exercised live yet — BUG-508's ДОРАБОТКА note: nothing calls this
// through a real relayout boundary today (BUG-493).
function _wa_drl_components(v) {
    v = String(v).trim();
    if (v === 'standard') return [1, 0, 0];
    if (v === 'constrained') return [0, 1, 0];
    if (v === 'no-limit') return [0, 0, 1];
    var m = v.match(/^dynamic-range-limit-mix\((.*)\)$/);
    if (!m) return null;
    var out = [0, 0, 0], total = 0;
    var parts = m[1].split(',');
    for (var i = 0; i < parts.length; i++) {
        var toks = parts[i].trim().split(/\s+/);
        if (toks.length !== 2) return null;
        var pct = parseFloat(toks[1]);
        var comp = _wa_drl_components(toks[0]);
        if (!comp || isNaN(pct)) return null;
        out[0] += comp[0] * pct; out[1] += comp[1] * pct; out[2] += comp[2] * pct;
        total += pct;
    }
    if (total <= 0) return null;
    return [out[0] / total, out[1] / total, out[2] / total];
}
function _wa_drl_fmt_pct(v) {
    v = Math.round(v * 10000) / 10000;
    return (v % 1 === 0 ? v.toFixed(0) : String(v)) + '%';
}
// Canonical `standard, constrained, no-limit` order, matching the Rust side.
function _wa_drl_serialize(c) {
    var EPS = 1e-6, names = ['standard', 'constrained', 'no-limit'];
    var nonzero = c.filter(function(x) { return Math.abs(x) > EPS; }).length;
    if (nonzero <= 1) {
        for (var i = 0; i < 3; i++) if (Math.abs(c[i]) > EPS) return names[i];
        return 'no-limit';
    }
    var parts = [];
    for (var i = 0; i < 3; i++) if (c[i] > EPS) parts.push(names[i] + ' ' + _wa_drl_fmt_pct(c[i] * 100));
    return 'dynamic-range-limit-mix(' + parts.join(', ') + ')';
}
function _wa_lerp_dynamic_range_limit(a, b, t) {
    var ca = _wa_drl_components(a), cb = _wa_drl_components(b);
    if (!ca || !cb) return t < 0.5 ? a : b;
    return _wa_drl_serialize([
        ca[0] + (cb[0] - ca[0]) * t,
        ca[1] + (cb[1] - ca[1]) * t,
        ca[2] + (cb[2] - ca[2]) * t,
    ]);
}

// CSS Gap Decorations L1 §4.7 — `column-rule-*`/`row-rule-*` width, color and
// inset longhands interpolate as `<gap-rule-list>`s (repeat() expansion, lcm of
// list lengths, premultiplied colours); the arithmetic lives in Rust
// (`style/values/rule_interp.rs`, native `_lumen_css_interpolate_gap_rule`).
var _wa_gap_prop_re = /^(column|row)Rule(Width|Color|Inset(Cap|Junction)(Start|End))$/;
function _wa_is_gap_prop(p) { return _wa_gap_prop_re.test(p); }

// Specified value -> something the Rust interpolator can parse: CSS-wide
// keywords become their value (all gap properties are non-inherited, so `unset`
// is `initial`), `currentcolor` becomes the target's computed `color`.
function _wa_gap_resolve(eff, prop, v) {
    if (v == null) return v;
    v = String(v).trim();
    var tgt = eff && eff.target;
    var kw = v.toLowerCase();
    var isColor = /Color$/.test(prop);
    var initial = /Width$/.test(prop) ? '3px' : (isColor ? 'currentcolor' : '0px');
    if (kw === 'initial' || kw === 'unset') {
        v = initial;
    } else if (kw === 'inherit') {
        v = initial;
        try {
            var par = tgt && tgt.parentElement;
            if (par) v = getComputedStyle(par)[prop] || initial;
        } catch (e) {}
    }
    if (isColor && /currentcolor/i.test(v)) {
        var cc = 'rgb(0, 0, 0)';
        try { cc = getComputedStyle(tgt).color || cc; } catch (e) {}
        v = v.replace(/currentcolor/gi, cc);
    }
    return v;
}

function _wa_gap_interp(prop, from, to, t) {
    var kebab = prop.replace(/[A-Z]/g, function(c) { return '-' + c.toLowerCase(); });
    var r = _lumen_css_interpolate_gap_rule(kebab, String(from), String(to), t);
    if (r == null) return _wa_gap_flip(kebab, t < 0.5 ? from : to);
    return r;
}

// The discretely flipped end, serialised as a computed value (`red` -> `rgb(255, 0, 0)`).
function _wa_gap_flip(kebab, v) {
    var c = _lumen_css_canonical_gap_rule(kebab, String(v));
    return c == null ? v : c;
}

// CSS Transitions L1 for the gap-decoration properties. The Rust
// `TransitionScheduler` only knows opacity/color/background-color/transform/
// height, so a transition of `*-rule-width|color|inset-*` is tracked here, in the
// one place that observes the value: `getComputedStyle()` reads. The first read
// of a property records its settled value (the before-change style); a later read
// that finds a different settled value starts a transition when the element's
// computed `transition-*` lists ask for one for this property, and until it ends
// the read answers the interpolated value (`_wa_gap_interp`, same arithmetic as
// Web Animations). Limits: a change nobody read in between is not seen, and the
// painted rules are not animated frame by frame (only the computed value is).
var _wa_gap_tr_name_re = /^(column|row)-rule-(width|color|inset-(cap|junction)-(start|end))$/;
var _wa_gap_tr = {};
var _wa_gap_tr_count = 0;
var _wa_gap_tr_clock_ms = null;

// One `performance.now()` per task: every read of one script turn sees one time.
// The reading lives until the next task (a zero timer), not until the next microtask: a
// synchronous flush inside a native (`getComputedStyle`) can run microtasks, and the animation
// timeline must not advance by the length of a layout in the middle of a script.
function _wa_gap_tr_clock() {
    if (_wa_gap_tr_clock_ms === null) {
        _wa_gap_tr_clock_ms = performance.now();
        var deadline = _lumen_now_ms();
        _lumen_timers.push({
            id: _lumen_timer_seq++, interval: null, nesting: 0, deadline: deadline,
            fn: function() { _wa_gap_tr_clock_ms = null; },
        });
        _lumen_request_wakeup(deadline);
    }
    return _wa_gap_tr_clock_ms;
}

// Longhand name -> every `transition-property` token that covers it, longhand
// last (shorthands `rule`, `column-rule`, `rule-width`, `row-rule-inset-cap`, ...).
function _wa_gap_tr_tokens(kebab) {
    var m = /^(column|row)-rule-(.*)$/.exec(kebab);
    var part = m[2], isInset = part.indexOf('inset-') === 0, p = part.split('-');
    var out = ['all'], axes = [m[1] + '-rule', 'rule'];
    for (var i = 0; i < axes.length; i++) {
        var pre = axes[i];
        if (isInset) {
            out.push(pre + '-inset', pre + '-inset-' + p[1], pre + '-inset-' + p[2]);
        } else {
            out.push(pre);
        }
        out.push(pre + '-' + part);
    }
    return out;
}

function _wa_gap_tr_split(list) {
    var out = [], depth = 0, cur = '';
    for (var i = 0; i < list.length; i++) {
        var c = list.charAt(i);
        if (c === '(') depth++;
        else if (c === ')') depth--;
        if (c === ',' && depth === 0) { out.push(cur.trim()); cur = ''; } else cur += c;
    }
    out.push(cur.trim());
    return out;
}

function _wa_gap_tr_seconds(tok) {
    var m = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)(ms|s)$/i.exec(tok || '');
    if (!m) return 0;
    return m[2].toLowerCase() === 'ms' ? parseFloat(m[1]) / 1000 : parseFloat(m[1]);
}

// Key of a transition in `_wa_gap_tr`/`_css_tr_by_key`: the element's own is `nid:property`, a
// pseudo-element's (CSS Transitions L1 §3 — it has its own style and its own before-change style)
// `nid::before:property`. The element form is unchanged, so the shell-event lookups that name an
// element's transition (`_css_js_owns_events`) keep reading the same key.
function _wa_tr_key(nid, pseudo, kebab) { return nid + ':' + (pseudo ? pseudo + ':' : '') + kebab; }

// Timing of the transition for `kebab` from the element's (or pseudo-element's) computed lists,
// or null.
function _wa_gap_tr_timing(nid, pseudo, kebab) {
    var props = _wa_gap_tr_split(_css_prop(nid, pseudo, 'transition-property').toLowerCase());
    var cover = _wa_motion_cover(kebab), idx = -1;
    for (var i = 0; i < props.length; i++) {
        if (cover.indexOf(props[i]) >= 0) idx = i;   // the last match wins
    }
    if (idx < 0) return null;
    var pick = function(name) {
        var l = _wa_gap_tr_split(_css_prop(nid, pseudo, name));
        return l[idx % l.length];
    };
    var dur = _wa_gap_tr_seconds(pick('transition-duration'));
    var delay = _wa_gap_tr_seconds(pick('transition-delay'));
    if (!(dur > 0)) return null;   // a zero duration never starts a transition
    return { dur: dur, delay: delay, easing: pick('transition-timing-function') || 'ease',
             discrete: pick('transition-behavior') === 'allow-discrete' };
}

// The element's or pseudo-element's style change: a named property got a new value.
function _wa_gap_tr_value(nid, pseudo, kebab, base) {
    var key = _wa_tr_key(nid, pseudo, kebab), rec = _wa_gap_tr[key];
    // CSS Transitions L1 §3: an element that is not rendered (`display: none`, no box) has no
    // before-change style, so it never starts a transition — nor does one that just became
    // rendered.
    var boxlessNow = function() { return _css_boxless(nid); };
    if (!rec) {
        // A page that reads many properties of many nodes would otherwise keep one record per
        // pair for good; forgetting them costs one missed before-change style, not a wrong value.
        if (++_wa_gap_tr_count > 50000) {
            _wa_gap_tr = {}; _wa_motion_by_nid = {}; _wa_motion_pseudo = {}; _wa_motion_pseudo_seeded = {};
            _wa_gap_tr_count = 1;
        }
        _wa_gap_tr[key] = { seen: base, run: null, boxless: boxlessNow() };
        if (!pseudo) (_wa_motion_by_nid[nid] || (_wa_motion_by_nid[nid] = {}))[kebab] = 1;
        return base;
    }
    // A property whose value is `currentcolor` follows every change of `color` in the computed
    // style, but its *specified* value did not change, so no transition starts on it (CSS Color
    // L4 §4.4; a `::marker` with `transition: all` and a new `color` starts one transition, on
    // `color` alone). `rec.cur` marks a property seeded with exactly the target's `color`.
    var tracksColor = rec.cur && base === _css_prop(nid, pseudo, 'color');
    if (tracksColor) rec.seen = base;
    var now, camel;
    if (base !== rec.seen) {
        // Clock and camel-case name are only needed when the value actually
        // moved; an unchanged read (the common case in a read loop) used to pay
        // a `performance.now`-backed clock and a regex allocation for nothing.
        now = _css_now();
        camel = kebab.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); });
        var from = rec.run ? _wa_gap_tr_current(rec, now, camel) : rec.seen;
        var timing = null;
        // Pairs that do not interpolate (overlap-join, mismatched lists) are
        // discrete and transition (flipping at 50%) only with
        // `transition-behavior: allow-discrete`.
        if (from !== base) {
            var flip = _wa_gap_tr_name_re.test(kebab)
                ? _lumen_css_interpolate_gap_rule(kebab, String(from), String(base), 0.5) == null
                : !_wa_motion_interpolable(camel, kebab, from, base);
            timing = _wa_gap_tr_timing(nid, pseudo, kebab);
            if (timing && flip && !timing.discrete) timing = null;
        }
        var boxless = boxlessNow();
        if (boxless || rec.boxless) timing = null;
        rec.boxless = boxless;
        rec.seen = base;
        // The running transition (if any) is cancelled by a changed end value; a new one
        // replaces it (CSS Transitions L1 §3 «start, replace and cancel»).
        var prevRun = rec.run;
        rec.run = timing ? { from: from, to: base, start: now, dur: timing.dur * 1000,
                             delay: timing.delay * 1000, easing: timing.easing } : null;
        _css_tr_cancel(prevRun);
        if (rec.run) _css_tr_start(nid, pseudo, kebab, camel, rec.run);
    } else if (rec.run && !rec.run.done && (boxlessNow() || !_wa_gap_tr_timing(nid, pseudo, kebab))) {
        // `transition-property` no longer names the property, or the combined duration is not
        // positive: the running transition is cancelled. Same for an element that stopped
        // generating a box (`display: none` on it or an ancestor): it runs no animation
        // (CSS Animations L1 §3), so the settled value is what the read answers — the end value
        // does not change, so only this branch sees the box go away.
        _css_tr_cancel(rec.run);
        rec.run = null;
    }
    if (!rec.run) return base;
    if (now === undefined) now = _css_now();
    if (camel === undefined) camel = kebab.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); });
    var cur = _wa_gap_tr_current(rec, now, camel);
    // A finished transition no longer overlays the value, but its object may still be played
    // again (`_css_tr_restore`).
    if (rec.run && rec.run.done) { rec.finishedRun = rec.run; rec.run = null; }
    return cur;
}

function _wa_gap_tr_current(rec, now, camel) {
    var r = rec.run;
    // A script that cancelled the transition or took its effect away leaves the end value; a
    // paused one stands still.
    if (r._anim && (r._anim._cx || !r._anim._eff)) return r.to;
    if (r.pausedAt != null) now = r.pausedAt;
    var raw = (now - r.start - r.delay) / r.dur;
    if (raw >= 1) { r.done = true; return r.to; }
    if (raw < 0) return r.from;   // inside the delay the effect fills backwards
    // The Rust side serialises `cubic-bezier()` through f32 (0.23333333 for 0.2333...), so
    // the eased progress is off by up to ~1e-6; snap it before the width is floored to a pixel.
    var eased = Math.round(_wa_ease(raw, r.easing) * 1e5) / 1e5;
    return _wa_motion_interp(camel, r.from, r.to, eased);
}

// CSS Animations L1 for the gap-decoration properties. The Rust `AnimationScheduler`
// only knows opacity/transform/color/background-color/height, so an `@keyframes`
// animation of `*-rule-width|color|inset-*` is evaluated here, at the same place as
// the transitions above: `getComputedStyle()` reads. The element's computed
// `animation-*` lists say which animations run; the keyframes come from the document's
// sheets (`_lumen_keyframes_json`); the first read that sees an animation starts its
// clock (one `performance.now()` per task, so every read of a turn agrees); the value
// is interpolated between the keyframes around the directed progress with the same
// Rust arithmetic as Web Animations (`_wa_interp_prop`). A keyframe missing at 0%/100%
// is the neutral keyframe — the underlying (settled) computed value. Later animations
// of the list win. Limits: only `getComputedStyle()` sees it (painted rules are not
// driven frame by frame; no `animationstart/iteration/end` events), no
// `animation-composition`, shorthand declarations of a keyframe (`column-rule: ...`) are
// not read. `getAnimations()` lists it through `_wa_gap_an_sync` below.

// The winning `@keyframes <name>` of the document as JSON, or null (a shim-level seam
// over the native so the unit tests can substitute it).
function _wa_gap_keyframes_json(name) {
    // The UA `@keyframes` of the view-transition tree live in the View Transitions shim.
    if (name.indexOf('-ua-view-transition-') === 0 && typeof _lumen_vt_ua_keyframes === 'function') {
        return _lumen_vt_ua_keyframes(name);
    }
    return _lumen_keyframes_json(name);
}

// The keyframes of `name` that declare the longhand `kebab`: [{offset, value, easing}]
// sorted by offset, one per offset (a later declaration wins), or null.
function _wa_gap_an_frames(kebab, name) {
    var json = _wa_gap_keyframes_json(name);
    if (json == null) return null;
    var frames = JSON.parse(json);
    var accept = {};
    accept[kebab] = 1;
    accept[kebab.replace(/^(column|row)-/, '')] = 1;   // `rule-width` sets both axes
    var out = [];
    for (var i = 0; i < frames.length; i++) {
        var val = null, easing = null, comp = null, decls = frames[i].decls;
        for (var j = 0; j < decls.length; j++) {
            if (accept[decls[j][0]]) val = decls[j][1];
            else if (decls[j][0] === 'animation-timing-function') easing = decls[j][1];
            else if (decls[j][0] === 'animation-composition') comp = decls[j][1];
        }
        if (val !== null) out.push({ offset: frames[i].offset, value: val, easing: easing, composite: comp });
    }
    out.sort(function(a, b) { return a.offset - b.offset; });
    var uniq = [];
    for (var k = 0; k < out.length; k++) {
        if (uniq.length && uniq[uniq.length - 1].offset === out[k].offset) uniq[uniq.length - 1] = out[k];
        else uniq.push(out[k]);
    }
    return uniq.length ? uniq : null;
}

// Progress of the animation as a number in [0, 1] before the keyframe easing
// (CSS Animations L1 §4.3 `animation-delay`, §3.6 iteration/direction, §4.8 fill), or
// null when the animation does not apply at `ms` (before the delay without a backwards
// fill, after the end without a forwards fill).
function _wa_gap_an_progress(t, ms) {
    var fill = t.fill, back = fill === 'backwards' || fill === 'both';
    var fwd = fill === 'forwards' || fill === 'both';
    var directed = function(raw, idx) {
        var odd = idx % 2 === 1;
        if (t.dir === 'reverse') return 1 - raw;
        if (t.dir === 'alternate') return odd ? 1 - raw : raw;
        if (t.dir === 'alternate-reverse') return odd ? raw : 1 - raw;
        return raw;
    };
    var elapsed = (ms - t.start) / 1000 - t.delay;
    if (elapsed < 0) return back ? directed(0, 0) : null;
    var ended = function() {
        if (!fwd) return null;
        var n = t.iters, frac = n % 1;
        return directed(frac === 0 ? 1 : frac, frac === 0 ? n - 1 : Math.floor(n));
    };
    if (!(t.dur > 0)) return ended();
    if (elapsed >= t.dur * t.iters) return ended();
    var idx = Math.floor(elapsed / t.dur);
    return directed((elapsed - idx * t.dur) / t.dur, idx);
}

// The animated value of `kebab` for `nid` given its settled value `base`, or `value`
// (what the transitions made of it) when no animation of the element touches it.
function _wa_gap_an_value(nid, kebab, base, value, pseudo) {
    var list = _css_an_update(nid, pseudo || null);
    if (!list.length) return _wa_replaced_effect_value(nid, kebab, pseudo, value);
    var ms = _css_now();
    // A custom property keeps its `--name` and interpolates by its registered syntax.
    var custom = kebab.charCodeAt(0) === 45 && kebab.charCodeAt(1) === 45;
    var camel = custom ? kebab : kebab.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); });
    var result = value, eff = null;
    for (var n = 0; n < list.length; n++) {
        var anim = list[n].anim, i = list[n].i;
        // A script that cancelled the animation, or replaced/removed its effect, took it off
        // the element: the settled value shows.
        if (anim._cx || anim._effRepl) continue;
        var rec = anim._c, name = anim._cname;
        var frames = _wa_gap_an_frames(kebab, name);
        if (!frames) continue;
        var tm = anim._eff._timing;
        var t = {
            start: rec.start,
            dur: tm.duration / 1000,
            delay: tm.delay / 1000,
            iters: tm.iterations,
            dir: tm.direction, fill: tm.fill
        };
        var p = _wa_gap_an_progress(t, rec.pausedAt !== null ? rec.pausedAt : ms);
        if (p === null) continue;
        if (!eff) eff = { target: _lumen_make_element(nid) };
        if (frames[0].offset > 0) frames.unshift({ offset: 0, value: base, easing: null });
        if (frames[frames.length - 1].offset < 1) frames.push({ offset: 1, value: base, easing: null });
        var a = 0;
        for (var f = 0; f < frames.length - 1; f++) { if (frames[f].offset <= p) a = f; }
        var from = frames[a], to = frames[a + 1];
        // `animation-composition` of a keyframe (CSS Animations L2 §3): `add`/`accumulate`
        // combine its value with the underlying one instead of replacing it.
        var comped = function(f) {
            if (!f.composite || f.composite === 'replace' || f.value == null) return f.value;
            return _wa_composite_value(camel, base, f.value, f.composite);
        };
        from = { offset: from.offset, value: comped(from), easing: from.easing };
        to = { offset: to.offset, value: comped(to), easing: to.easing };
        var local = (p - from.offset) / (to.offset - from.offset);
        // `animation-timing-function` shapes every keyframe interval (a keyframe's own
        // declaration wins); snapped like the transitions' eased progress.
        var tfs = list.lists['timing-function'];
        local = Math.round(_wa_ease(local, from.easing || tfs[i % tfs.length]) * 1e5) / 1e5;
        result = custom
            ? _wa_interp_prop(camel, _wa_custom_font_lengths(eff.target, String(from.value).trim()),
                              _wa_custom_font_lengths(eff.target, String(to.value).trim()), local)
            : _wa_motion_interp(camel, _wa_motion_resolve(eff, camel, from.value),
                                _wa_motion_resolve(eff, camel, to.value), local);
    }
    return _wa_replaced_effect_value(nid, kebab, pseudo, result);
}

// True once any CSS animation's effect has been replaced by a script — until then the overlay
// skips the scan below on every property read.
var _wa_eff_repl_seen = false;

// A CSS animation whose effect a script replaced paints the new effect's own keyframes on the
// animation's clock instead of the `@keyframes` its `animation-name` still matches (CSS
// Animations L2 §«CSSAnimation.effect»). Read-time like the transitions: the settled computed
// value is the base and nothing is written into the target's inline style.
function _wa_replaced_effect_value(nid, kebab, pseudo, value) {
    if (!_wa_eff_repl_seen) return value;
    var camel = kebab.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); });
    for (var i = 0; i < _wa_animations.length; i++) {
        var a = _wa_animations[i], e = a._eff;
        if (!a._css || !a._effRepl || a._cx || !e || !e.target) continue;
        if (e.target.__nid__ !== nid || (e.pseudoElement || null) !== (pseudo || null)) continue;
        var ct = _css_ct(a);
        if (ct === null) continue;
        var p = _wa_iter_progress(e._timing, ct);
        if (p === -1 || p === -2) continue;
        var styles = _wa_compute_at_p(e, p);
        if (styles[camel] != null) value = String(styles[camel]);
    }
    return value;
}

// ── BUG-1293: read-time CSS Transitions / Animations for every property ──────
// The gap-decoration machinery above is the pattern: the Rust schedulers start a
// transition or animation on the next frame, so a script that changes a style and
// reads it back in the same task (`getComputedStyle()`, `getAnimations()`) saw the
// settled value and an empty animation list. `getComputedStyle()` is the one place that
// observes the value synchronously, so the overlay lives there for every animatable
// property: the first read records the settled (before-change) value, a later read that
// finds a different one starts a transition when the element's `transition-*` lists ask
// for it, a read that finds an `animation-name` evaluates the `@keyframes` on the same
// clock. The change is detected on the *computed* value (`_lumen_get_computed_value`)
// for the properties layout replaces by used px (`width`, `margin-*`, ...), so an
// `auto` that resolves to another size is not mistaken for a style change.
var _wa_motion_used_re = /^(width|height|top|right|bottom|left|padding-(top|right|bottom|left)|margin-(top|right|bottom|left))$/;
var _wa_motion_by_nid = {};
// Pseudo-element snapshots: node → { '::before': { kebab: 1 } }, and the set already taken.
// A pseudo-element has its own style, so its own before-change style (CSS Transitions L1 §3).
var _wa_motion_pseudo = {};
var _wa_motion_pseudo_seeded = {};
var _wa_motion_native_re = /^(opacity|transform|color|background-color|height)$/;
// Properties the overlay never touches: custom and vendor-prefixed ones, and the
// `transition-*`/`animation-*` longhands that drive it.
function _wa_motion_eligible(kebab) {
    return kebab.charCodeAt(0) !== 45 && kebab.indexOf('transition') !== 0 && kebab.indexOf('animation') !== 0;
}

// The element the interpolation in flight belongs to: `translate*()` percentages need its box.
var _wa_motion_nid = null;
function _wa_motion_box() {
    var w = 0, h = 0;
    if (_wa_motion_nid != null) {
        try {
            var el = _lumen_make_element(_wa_motion_nid);
            w = el.offsetWidth || 0; h = el.offsetHeight || 0;
        } catch (e) {}
    }
    return [w, h];
}

// The before-change style of *every* property, taken once per element. A transition belongs to
// `transition-property`, not to what the page happened to read: with `transition: all`, setting
// `div.style.left` after reading only `color` still starts a `left` transition (CSS Transitions
// L1 §3, «before-change style»). The per-property record `_wa_gap_tr_value` makes on a read is
// therefore seeded from one full snapshot at the element's first observation — that is the
// style the page last saw, and what a later `_wa_motion_tr_sync` compares against.
var _wa_motion_seeded = {};
// A shorthand (`margin`, `border-width`) or a logical alias of a physical property
// (`margin-block-start` over `margin-top`, `inset-block-start` over `top`) carries the same
// change a second time: `transition-property` names longhands only, so a transition per key
// would list — and interpolate — one change twice. Reads still animate whatever the page asks
// for; these two patterns keep the snapshot to the longhands nothing derives from.
var _wa_motion_shorthand_re = /^(all|block-step|border(-(width|style|color|image|radius))?|columns?|column-rule(-(break|inset.*|style|visibility-items|width))?|contain-intrinsic-size|container|flex(-flow)?|font(-variant)?|gap|grid-(area|column|row|gap|column-gap|row-gap)|inset|list-style|margin|mask|outline|overflow|padding|place-.+|rule.*|scroll-margin|scroll-padding|text-decoration|text-emphasis|text-wrap|white-space)$/;
var _wa_motion_logical_re = /-(block|inline)(-\w+)?$|^(block|inline)-(size|start|end)$|^(min|max)-(block|inline)-size$|^border-(block|inline)-|^border-(start|end)-(start|end)-radius$|^overscroll-behavior-(block|inline)$/;
function _wa_motion_seedable(kebab) {
    return _wa_motion_eligible(kebab) && !_wa_motion_shorthand_re.test(kebab)
        && !_wa_motion_logical_re.test(kebab);
}
function _wa_motion_seed(nid) {
    if (_wa_motion_seeded[nid]) return;
    var entries;
    try { entries = _lumen_style_entries(nid, null); } catch (e) { return; }
    // Not rendered (no style map yet): the next observation seeds instead, or the page would
    // lose every transition this element starts after it enters the document.
    if (!entries.length) return;
    // Same bound as `_wa_gap_tr_value`, and the same wholesale forget: one snapshot is ~300
    // records, so a page reading every element would otherwise keep one per property for good.
    // The seeds go with the records, so the next observation starts a fresh baseline.
    if (_wa_gap_tr_count + entries.length > 50000) {
        _wa_gap_tr = {}; _wa_motion_by_nid = {}; _wa_motion_seeded = {};
        _wa_motion_pseudo = {}; _wa_motion_pseudo_seeded = {}; _wa_gap_tr_count = 1;
    }
    _wa_motion_seeded[nid] = 1;
    var boxless = _css_boxless(nid);
    var snapColor = _wa_snapshot_color(entries);
    var props = _wa_motion_by_nid[nid] || (_wa_motion_by_nid[nid] = {});
    for (var i = 0; i < entries.length; i++) {
        var kebab = entries[i][0], base = entries[i][1];
        if (!_wa_motion_seedable(kebab) || base === '') continue;
        // The exact value `_wa_motion_read` detects a change on: used px where layout replaces
        // the computed one, the function list of `transform`.
        if (kebab === 'transform') base = _lumen_get_transform_list(nid) || base;
        else if (_wa_motion_used_re.test(kebab)) base = _lumen_get_computed_value(nid, kebab) || base;
        else if (kebab === 'background-image') base = _lumen_resolve_css_urls(base);
        if (!_wa_gap_tr[nid + ':' + kebab]) {
            _wa_gap_tr[nid + ':' + kebab] = { seen: base, run: null, boxless: boxless,
                                              cur: _wa_follows_color(kebab, base, snapColor) };
            _wa_gap_tr_count++;
        }
        props[kebab] = 1;
    }
    _wa_motion_seed_pseudos(nid, boxless);
}

// CSSANIM-MODEL-3 срез 2: the document's style change event. A transition belongs to
// `transition-property`, so a change nobody read starts one too — but its before-change value
// only exists in the snapshot the pending recompute replaces, and a lazy seed here would read
// the new style instead. Rust keeps the entries of every node whose style names a transition,
// diffs them against the recomputed ones (`_lumen_style_change_events`) and this starts the
// `CSSTransition` for every property that moved — the same `_wa_gap_tr_value` a read uses.
//
// The node is deliberately *not* added to `_wa_motion_by_nid`: that set is what every later
// `getComputedStyle()`-driven sweep re-reads (~300 properties per element), and a document that
// never read this element must not grow it. A page that does read the element again takes the
// full snapshot in `_wa_motion_seed`, which keeps the records made here.
//
// Only `document.getAnimations()` asks for this: an element's own `getAnimations()` is answered
// from what the page already observed (WPT has no case where it must find its siblings' work).
// A transition on a pseudo-element of an element nobody read stays invisible — the entries of an
// element carry no pseudo snapshot.
function _wa_motion_stale_seed() {
    if (typeof _lumen_style_change_events !== 'function') return false;
    var events;
    try { events = JSON.parse(_lumen_style_change_events()); } catch (e) { return false; }
    for (var i = 0; i < events.length; i++) {
        var nid = events[i][0], snapColor = events[i][1], pairs = events[i][2];
        // The page read this element: `_wa_motion_seed` took its whole style and the sweep below
        // compares every property of it anyway.
        if (_wa_motion_seeded[nid]) continue;
        var boxless = _css_boxless(nid);
        for (var j = 0; j < pairs.length; j++) {
            var kebab = pairs[j][0], from = pairs[j][1];
            if (!_wa_motion_seedable(kebab) || from === '') continue;
            var key = nid + ':' + kebab;
            if (!_wa_gap_tr[key]) {
                if (++_wa_gap_tr_count > 50000) {
                    _wa_gap_tr = {}; _wa_motion_by_nid = {}; _wa_motion_pseudo = {};
                    _wa_motion_pseudo_seeded = {}; _wa_gap_tr_count = 1;
                }
                _wa_gap_tr[key] = { seen: from, run: null, boxless: boxless,
                                    cur: _wa_follows_color(kebab, from, snapColor) };
            }
            _wa_motion_read(nid, null, kebab, pairs[j][2]);
        }
    }
    return true;
}

// The `color` of a computed-style snapshot (`_lumen_get_computed_style_entries` pairs).
function _wa_snapshot_color(entries) {
    for (var i = 0; i < entries.length; i++) if (entries[i][0] === 'color') return entries[i][1];
    return '';
}

// Is this property's value nothing but the target's `color` (`border-top-color: currentcolor`)?
// Its computed value moves with `color`, its specified value does not.
function _wa_follows_color(kebab, base, snapColor) {
    return kebab !== 'color' && /-color$/.test(kebab) && snapColor !== '' && base === snapColor;
}

// The same snapshot for the element's `::before`/`::after`/`::marker`: a pseudo-element has its
// own style, so its own before-change value and its own `transition-*` lists (CSS Transitions
// L1 §3), and the element's read is the style change event that carries it. Only a pseudo that
// asks for a transition is snapshotted — an icon that only has `content`/`position` pays one
// short read.
//
// shortcut: a pseudo that *starts* naming a transition after its node's first read has no
// before-change value, so its first transition is not modelled; the same limit the element
// itself has for `transition-*`, but here the snapshot is not worth its cost on every pseudo.
function _wa_motion_seed_pseudos(nid, boxless) {
    var list = _wa_pseudo_targets({ __nid__: nid });
    for (var i = 0; i < list.length; i++) {
        var pseudo = list[i], seedKey = nid + pseudo;
        if (_wa_motion_pseudo_seeded[seedKey]) continue;
        if (!_wa_gap_tr_positive(_css_prop(nid, pseudo, 'transition-duration'))) continue;
        var entries;
        try { entries = JSON.parse(_lumen_get_computed_style_pseudo_entries(nid, pseudo.slice(2))); } catch (e) { continue; }
        if (!entries.length) continue;
        if (_wa_gap_tr_count + entries.length > 50000) {
            _wa_gap_tr = {}; _wa_motion_by_nid = {}; _wa_motion_seeded = {};
            _wa_motion_pseudo = {}; _wa_motion_pseudo_seeded = {}; _wa_gap_tr_count = 1;
        }
        _wa_motion_pseudo_seeded[seedKey] = 1;
        var byNode = _wa_motion_pseudo[nid] || (_wa_motion_pseudo[nid] = {});
        var props = byNode[pseudo] || (byNode[pseudo] = {});
        var snapColor = _wa_snapshot_color(entries);
        for (var e = 0; e < entries.length; e++) {
            var kebab = entries[e][0], base = entries[e][1];
            if (!_wa_motion_seedable(kebab) || base === '') continue;
            if (kebab === 'background-image') base = _lumen_resolve_css_urls(base);
            var key = _wa_tr_key(nid, pseudo, kebab);
            if (!_wa_gap_tr[key]) {
                _wa_gap_tr[key] = { seen: base, run: null, boxless: boxless,
                                    cur: _wa_follows_color(kebab, base, snapColor) };
                _wa_gap_tr_count++;
            }
            props[kebab] = 1;
        }
    }
}

// Does this `transition-duration` list name any non-zero duration?
function _wa_gap_tr_positive(list) {
    var parts = _wa_gap_tr_split(String(list || '')), any = false;
    for (var i = 0; i < parts.length; i++) if (_wa_gap_tr_seconds(parts[i]) > 0) any = true;
    return any;
}

function _wa_motion_read(nid, pseudo, kebab, resolved) {
    // A property the snapshot does not carry is not computed here, so nothing animates it.
    if (resolved === '') return resolved;
    var rec = _wa_gap_tr[_wa_tr_key(nid, pseudo, kebab)];
    // The frame loop's scheduler drives opacity/transform/colours/height itself and writes
    // the live value into the snapshot: that value is not a style change.
    if (!pseudo && _wa_motion_native_re.test(kebab) && _lumen_computed_is_animated(nid, kebab)) {
        if (rec) {
            var run = rec.run;
            if (run && run._anim) {
                // A transition the overlay started that the scheduler now drives: it is over
                // when the style stops asking for it, otherwise the scheduler's events end it.
                if (!run.done && !_wa_gap_tr_timing(nid, pseudo, kebab)) _css_tr_cancel(run);
                else run._anim._ev = true;
            }
            rec.run = null;
            rec.native = true;
        }
        return resolved;
    }
    var computed = !pseudo && kebab === 'transform' ? (_lumen_get_transform_list(nid) || resolved)
                 : !pseudo && _wa_motion_used_re.test(kebab) ? (_lumen_get_computed_value(nid, kebab) || resolved) : resolved;
    // The scheduler is done with it: the settled value is the new baseline, not a change.
    if (rec && rec.native) { rec.native = false; rec.seen = computed; }
    _wa_motion_nid = nid;
    var v = _wa_gap_an_value(nid, kebab, computed, _wa_gap_tr_value(nid, pseudo, kebab, computed), pseudo || null);
    _wa_motion_nid = null;
    // Nothing in flight: the resolved view (a used px, a `matrix()`) stands.
    return v === computed ? resolved : v;
}

// Every `transition-property` token that covers `kebab`: `all`, the longhand, and the
// shorthands it belongs to (`margin-left` <- `margin`, `border-top-color` <- `border-top`,
// `border-color`, `border`, ...).
var _wa_motion_shorthands = {
    'margin': 1, 'padding': 1, 'border': 1, 'border-top': 1, 'border-right': 1, 'border-bottom': 1,
    'border-left': 1, 'border-width': 1, 'border-style': 1, 'border-color': 1, 'border-radius': 1,
    'border-image': 1, 'outline': 1, 'background': 1, 'background-position': 1, 'font': 1, 'flex': 1,
    'gap': 1, 'grid-gap': 1, 'text-decoration': 1, 'overflow': 1, 'inset': 1, 'scroll-margin': 1,
    'scroll-padding': 1, 'mask': 1, 'columns': 1, 'column-rule': 1, 'list-style': 1, 'grid-area': 1,
    'grid-row': 1, 'grid-column': 1, 'place-content': 1, 'place-items': 1, 'place-self': 1,
    'text-emphasis': 1, 'offset': 1, 'border-block': 1, 'border-inline': 1, 'margin-block': 1,
    'margin-inline': 1, 'padding-block': 1, 'padding-inline': 1, 'inset-block': 1, 'inset-inline': 1
};
function _wa_motion_cover(kebab) {
    if (_wa_gap_tr_name_re.test(kebab)) return _wa_gap_tr_tokens(kebab);
    var out = ['all', kebab], p = kebab.split('-');
    var corner = /^border-(top|bottom)-(left|right)-radius$/.test(kebab);
    for (var n = p.length - 1; n > 0 && !corner; n--) {
        var pre = p.slice(0, n).join('-');
        if (_wa_motion_shorthands[pre]) out.push(pre);
    }
    var side = /^border-(top|right|bottom|left)-(width|style|color)$/.exec(kebab);
    if (side) out.push('border-' + side[2]);
    if (/^border-(top|bottom)-(left|right)-radius$/.test(kebab)) out.push('border-radius');
    if (/^(row|column)-gap$/.test(kebab)) out.push('gap', 'grid-gap');
    if (/^(top|right|bottom|left)$/.test(kebab)) out.push('inset');
    if (/^background-position-[xy]$/.test(kebab)) out.push('background-position', 'background');
    if (/^(overflow)-[xy]$/.test(kebab)) out.push('overflow');
    // Longest first would not matter: the last match in the list wins, `all` is first.
    return out.reverse();
}

// Number+unit of one token, or null.
function _wa_motion_num(tok) {
    var m = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)([a-z%]*)$/i.exec(tok);
    return m ? { n: parseFloat(m[1]), unit: m[2].toLowerCase() } : null;
}

function _wa_motion_fmt(n) {
    return String(+n.toFixed(6));
}

// Component-wise interpolation of a whitespace-separated list of numbers with units, or
// null when the shapes differ (token counts, a non-numeric token that is not equal on
// both sides, units that do not mix).
var _wa_motion_integer_re = /^(zIndex|order|columnCount|orphans|widows)$/;
function _wa_motion_lerp_tokens(a, b, t, integer) {
    var ta = String(a).trim().split(/\s+/), tb = String(b).trim().split(/\s+/);
    if (ta.length !== tb.length) return null;
    var out = [];
    for (var i = 0; i < ta.length; i++) {
        if (ta[i] === tb[i]) { out.push(ta[i]); continue; }
        var x = _wa_motion_num(ta[i]), y = _wa_motion_num(tb[i]);
        if (!x || !y) return null;
        if (x.unit === y.unit) {
            var v = x.n + (y.n - x.n) * t;
            out.push((integer ? String(Math.floor(v + 0.5)) : _wa_motion_fmt(v)) + x.unit);
            continue;
        }
        var sx = _wa_unit_scale[x.unit], sy = _wa_unit_scale[y.unit];
        if (x.n === 0 && !x.unit) { sx = sy; }
        else if (y.n === 0 && !y.unit) { sy = sx; }
        if (!sx || !sy || sx[0] !== sy[0]) return null;
        out.push(_wa_motion_fmt(x.n * sx[1] + (y.n * sy[1] - x.n * sx[1]) * t) + sx[0]);
    }
    return out.join(' ');
}

// CSS Color 4 §12.3: interpolate in premultiplied sRGB.
function _wa_motion_lerp_color(a, b, t) {
    var ca = _wa_color_rgba(a), cb = _wa_color_rgba(b);
    if (!ca || !cb) return null;
    return _wa_mix_rgba(ca, cb, t);
}

function _wa_mix_rgba(ca, cb, t) {
    var aa = ca[3] / 255, ab = cb[3] / 255;
    var al = Math.max(0, Math.min(1, aa + (ab - aa) * t));
    var ch = function(i) {
        if (al === 0) return 0;
        var v = (ca[i] * aa + (cb[i] * ab - ca[i] * aa) * t) / al;
        return Math.max(0, Math.min(255, Math.round(v)));
    };
    if (al === 1) return 'rgb(' + ch(0) + ', ' + ch(1) + ', ' + ch(2) + ')';
    return 'rgba(' + ch(0) + ', ' + ch(1) + ', ' + ch(2) + ', ' + _wa_motion_fmt(al) + ')';
}

function _wa_motion_is_color(camel) {
    return /Color$/.test(camel) || camel === 'color' || camel === 'fill' || camel === 'stroke';
}

// The interpolated value, or null when the pair does not interpolate (the caller flips
// discretely at 50%, CSS Values 4 §4.4).
function _wa_motion_try(camel, from, to, t) {
    from = String(from); to = String(to);
    if (_wa_gap_prop_re.test(camel)) {
        var kebab = camel.replace(/[A-Z]/g, function(c) { return '-' + c.toLowerCase(); });
        return _lumen_css_interpolate_gap_rule(kebab, from, to, t);
    }
    if (camel === 'transform') {
        var box = /[%(]/.test(from + to) ? _wa_motion_box() : [0, 0];
        return _lumen_css_interpolate_transform(from, to, t, box[0], box[1]);
    }
    if (camel === 'letterSpacing' || camel === 'wordSpacing') {
        // `normal` is 0 for interpolation (CSS Text 3 §8.1, §8.2).
        if (from === to) return from;
        // The ends themselves keep their keyword: `normal` at progress 0, not `0px`.
        // (`word-spacing: normal` computes to `0px`, so only `letter-spacing` keeps it.)
        if (camel === 'letterSpacing' && t === 0 && from === 'normal') return from;
        if (camel === 'letterSpacing' && t === 1 && to === 'normal') return to;
        if (from === 'normal') from = '0px';
        if (to === 'normal') to = '0px';
    }
    from = _wa_canon_prop(camel, from); to = _wa_canon_prop(camel, to);
    var lp = _wa_lp_interp(camel, from, to, t);
    if (lp != null) return lp;
    if (_wa_motion_is_color(camel)) return _wa_motion_lerp_color(from, to, t);
    var seq = _wa_motion_seq_try(camel, from, to, t);
    if (seq !== undefined) return seq;
    var r = _wa_motion_lerp_tokens(from, to, t, _wa_motion_integer_re.test(camel));
    return r == null ? null : _wa_motion_clamp(camel, r);
}

// Value ranges: an overshooting timing function (`cubic-bezier(.., 2, ..)`, `at (1.5)`) may not
// carry an opacity outside [0, 1] or a size below 0 (CSS Values 4 §4.5.3 "range clamping").
var _wa_motion_unit_range_re = /^(opacity|fillOpacity|strokeOpacity|floodOpacity|stopOpacity|shapeImageThreshold)$/;
var _wa_motion_nonneg_re = /^(width|height|(min|max)(Width|Height)|padding(Top|Right|Bottom|Left)?|border(Top|Right|Bottom|Left)?Width|border(Top|Bottom)?(Left|Right)?Radius|outlineWidth|fontSize|flexGrow|flexShrink|columnWidth|gap|rowGap|columnGap|strokeWidth|tabSize|scrollPadding.*)$/;
function _wa_motion_clamp(camel, v) {
    var lo, hi = Infinity;
    if (_wa_motion_unit_range_re.test(camel)) { lo = 0; hi = 1; }
    else if (_wa_motion_nonneg_re.test(camel)) lo = 0;
    else return v;
    return v.split(' ').map(function(tok) {
        var n = _wa_motion_num(tok);
        if (!n) return tok;
        var c = Math.min(hi, Math.max(lo, n.n));
        return c === n.n ? tok : _wa_motion_fmt(c) + n.unit;
    }).join(' ');
}

function _wa_motion_interp(camel, from, to, t) {
    if (_wa_gap_prop_re.test(camel)) return _wa_gap_interp(camel, from, to, t);
    var r = _wa_motion_try(camel, from, to, t);
    if (r != null) return r;
    var end = t < 0.5 ? from : to;
    // CSS Display 4 §2.1: `display` animates discretely but is the visible end for the whole
    // run when only one end is `none` (it flips at 50% only between two visible values).
    if (camel === 'display') {
        if (String(from) === 'none') return to;
        if (String(to) === 'none') return from;
    }
    if (camel === 'transform') {
        // The end a flip lands on is a computed value too: `rotate(30deg)` -> `matrix(...)`.
        var box = _wa_motion_box();
        var res = _lumen_css_resolve_transform(String(end), box[0], box[1]);
        return res == null ? end : res;
    }
    return _wa_canon_prop(camel, end);
}

function _wa_motion_interpolable(camel, kebab, from, to) {
    return _wa_motion_try(camel, from, to, 0.5) != null;
}

// CSS-wide keywords in a keyframe (BUG-1437): `from { tab-size: initial }` interpolates the
// computed value, not the word. `initial` is the property's initial value, `inherit` the
// parent's computed value, `unset` one of the two by the property's inheritance. `revert*`
// and anything else stay as written.
function _wa_wide_resolve(tgt, camel, v) {
    if (v == null) return v;
    var kw = String(v).trim().toLowerCase();
    if (kw !== 'initial' && kw !== 'inherit' && kw !== 'unset') return v;
    var kebab = camel.replace(/[A-Z]/g, function(c) { return '-' + c.toLowerCase(); });
    if (kw === 'unset') kw = _lumen_css_is_inherited(kebab) ? 'inherit' : 'initial';
    if (kw === 'inherit') {
        var par = tgt && tgt.parentElement;
        if (par) {
            try {
                var pv = getComputedStyle(par)[camel];
                if (pv) return pv;
            } catch (e) {}
        }
    }
    if (kebab === 'display') return 'inline';
    var init = _lumen_css_initial_value(kebab);
    return init == null || init === '' ? v : init;
}

// Canonical computed text of the properties whose value is more than a number (`50px
// each-line hanging` -> `50px hanging each-line`); anything else, and a value the engine
// rejects, stays as it is.
var _wa_canon_text_re = /^(textIndent|tabSize)$/;
function _wa_canon_prop(camel, v) {
    if (v == null || !_wa_canon_text_re.test(camel)) return v;
    try {
        var c = _lumen_css_canonical_text(camel.replace(/[A-Z]/g, function(m) { return '-' + m.toLowerCase(); }), String(v));
        return c == null ? v : c;
    } catch (e) { return v; }
}

// <length-percentage> as {pct, px} for `Npx`, `N%`, `0` and `calc()` sums of those; null for
// anything else. Only the sums `calc(100% + 50px)` needs: no `*`, no nesting, one unit family.
function _wa_lp_parse(tok) {
    tok = String(tok).trim();
    var m = /^calc\((.*)\)$/i.exec(tok), body = m ? m[1] : tok;
    var parts = body.split(/\s+([+-])\s+/), pct = 0, px = 0, sign = 1;
    for (var i = 0; i < parts.length; i++) {
        if (i % 2 === 1) { sign = parts[i] === '-' ? -1 : 1; continue; }
        var n = _wa_motion_num(parts[i]);
        if (!n) return null;
        if (n.unit === '%') pct += sign * n.n;
        else if (n.unit === '' && n.n === 0) continue;
        else if (_wa_unit_scale[n.unit] && _wa_unit_scale[n.unit][0] === 'px') px += sign * n.n * _wa_unit_scale[n.unit][1];
        else return null;
    }
    return { pct: pct, px: px };
}

function _wa_lp_fmt(lp) {
    var pct = +lp.pct.toFixed(6), px = +lp.px.toFixed(6);
    if (px === 0) return pct === 0 ? '0px' : _wa_motion_fmt(pct) + '%';
    if (pct === 0) return _wa_motion_fmt(px) + 'px';
    return 'calc(' + _wa_motion_fmt(pct) + '% ' + (px < 0 ? '- ' : '+ ') + _wa_motion_fmt(Math.abs(px)) + 'px)';
}

// `text-indent` as [length-percentage, sorted modifiers].
function _wa_text_indent_parts(v) {
    var toks = _wa_split_top(v, ' ');
    return toks.length ? [toks[0], toks.slice(1).sort().join(' ')] : null;
}

// Interpolation of a pair that mixes percentages and lengths (`calc(100% + 20px)`): the
// result is the sum of both parts. null when the pair is not such a pair, so the plain
// per-token interpolation (same unit) handles it.
function _wa_lp_interp(camel, from, to, t) {
    from = String(from).trim(); to = String(to).trim();
    var mods = '';
    if (camel === 'textIndent') {
        var pf = _wa_text_indent_parts(from), pt = _wa_text_indent_parts(to);
        if (!pf || !pt) return null;
        if (pf[1] !== pt[1]) return null;   // `hanging`/`each-line` differ: discrete
        from = pf[0]; to = pt[0]; mods = pf[1] ? ' ' + pf[1] : '';
    } else {
        return null;
    }
    var a = _wa_lp_parse(from), b = _wa_lp_parse(to);
    if (!a || !b) return null;
    // Same single unit on both ends is the plain interpolation's business.
    if ((a.pct === 0 && b.pct === 0) || (a.px === 0 && b.px === 0 && !/calc\(/i.test(from + to))) return null;
    return _wa_lp_fmt({ pct: a.pct + (b.pct - a.pct) * t, px: a.px + (b.px - a.px) * t }) + mods;
}

// Web Animations §5.4.2 `add`/`accumulate` for `text-indent`: the lengths add when the
// `hanging`/`each-line` parts agree, otherwise the added value replaces the underlying one.
function _wa_composite_text_indent(under, v) {
    var u = _wa_text_indent_parts(_wa_canon_prop('textIndent', under)), w = _wa_text_indent_parts(_wa_canon_prop('textIndent', v));
    if (!u || !w || u[1] !== w[1]) return _wa_canon_prop('textIndent', v);
    var a = _wa_lp_parse(u[0]), b = _wa_lp_parse(w[0]);
    if (!a || !b) return _wa_canon_prop('textIndent', v);
    return _wa_canon_prop('textIndent', _wa_lp_fmt({ pct: a.pct + b.pct, px: a.px + b.px }) + (w[1] ? ' ' + w[1] : ''));
}

// A keyframe's specified value as something `_wa_motion_try` reads: colours in their
// canonical `rgb()` form (`currentcolor` is the element's own colour).
function _wa_motion_resolve(eff, camel, v) {
    if (_wa_gap_prop_re.test(camel)) return _wa_gap_resolve(eff, camel, v);
    if (v == null) return v;
    v = _wa_canon_prop(camel, _wa_wide_resolve(eff && eff.target, camel, String(v).trim()));
    if (_wa_motion_is_color(camel)) {
        if (/^currentcolor$/i.test(v)) {
            try { return getComputedStyle(eff.target).color || v; } catch (e) { return v; }
        }
        var c = _lumen_css_canonical_color(v);
        return c == null ? v : c;
    }
    return v;
}

// `element.getAnimations()` for the transitions the overlay started: re-read every property
// of the element the overlay has a settled value for (the read is what notices the change),
// which starts and cancels the `CSSTransition` objects (`_css_tr_start`/`_css_drop`), and let
// the ones that are over leave the list.
//
// A sweep is only worth its cost after a style recompute: the walk is one computed-style read
// per snapshotted property, and a page that reads `getAnimations()`/`playState` in a loop
// (`_css_refresh`, `_css_tr_prune`) would pay it every time. `_lumen_style_epoch` counts the
// recomputes the flush has published; the read before it flushes whatever the page changed,
// so a mutation always moves the epoch past the last sweep of this element.
var _wa_motion_synced = {};
function _wa_motion_tr_sync(target, flushed) {
    var nid = target && target.__nid__;
    if (nid == null) return;
    var props = _wa_motion_by_nid[nid];
    if (!props) return;
    // Force the recompute the sweep is about; the document path already paid it
    // (`_wa_motion_stale_seed`), and one native call per node is its largest cost there.
    if (!flushed) _lumen_get_computed_style(nid, 'display');
    var epoch = typeof _lumen_style_epoch === 'function' ? _lumen_style_epoch() : 0;
    if (epoch !== 0 && _wa_motion_synced[nid] === epoch) return;
    _wa_motion_synced[nid] = epoch;
    for (var kebab in props) {
        if (_wa_motion_eligible(kebab)) {
            var resolved = _lumen_computed_property(nid, kebab);
            if (resolved !== '') _wa_motion_read(nid, null, kebab, resolved);
        }
        var a = _css_tr_by_key[nid + ':' + kebab];
        if (a && !_css_relevant(a)) _css_tr_retire(nid, null, kebab);
    }
    // The pseudo-elements' own transitions, discovered by the same sweep.
    var pseudos = _wa_motion_pseudo[nid] || {};
    for (var pseudo in pseudos) {
        for (var pk in pseudos[pseudo]) {
            if (_wa_motion_eligible(pk)) {
                var pv = _css_prop(nid, pseudo, pk);
                if (pv !== '') _wa_motion_read(nid, pseudo, pk, pv);
            }
            var pa = _css_tr_by_key[_wa_tr_key(nid, pseudo, pk)];
            if (pa && !_css_relevant(pa)) _css_tr_retire(nid, pseudo, pk);
        }
    }
}

function _wa_motion_has_frames(name) {
    return _wa_gap_keyframes_json(name) != null;
}

// ── BUG-1305: shorthands, `<bg-size>` and `<shadow>` lists in Web Animations ──

// Splits on top-level whitespace, `,` or `/` — `rgb(0, 0, 0)` and `calc(1px + 2px)`
// stay in one piece. Whitespace mode drops empty pieces.
function _wa_split_top(s, sep) {
    var out = [], depth = 0, cur = '';
    s = String(s);
    for (var i = 0; i < s.length; i++) {
        var c = s.charAt(i);
        if (c === '(') depth++;
        else if (c === ')') depth--;
        if (depth === 0 && (sep === ' ' ? /\s/.test(c) : c === sep)) {
            out.push(cur.trim());
            cur = '';
        } else {
            cur += c;
        }
    }
    out.push(cur.trim());
    return sep === ' ' ? out.filter(function(x) { return x !== ''; }) : out;
}

// Shorthands whose value is a 1-4 token box (CSS 2.1 §8.3) or corner list. A keyframe naming
// one animates its longhands (Web Animations 1 §5.3 "shorthand → longhands").
var _wa_sh_sides = ['Top', 'Right', 'Bottom', 'Left'];
var _wa_sh_corners = ['TopLeft', 'TopRight', 'BottomRight', 'BottomLeft'];
var _wa_shorthands = {
    borderWidth:  { pre: 'border', post: 'Width',  parts: _wa_sh_sides },
    borderColor:  { pre: 'border', post: 'Color',  parts: _wa_sh_sides },
    borderStyle:  { pre: 'border', post: 'Style',  parts: _wa_sh_sides },
    borderRadius: { pre: 'border', post: 'Radius', parts: _wa_sh_corners },
    margin:       { pre: 'margin', post: '',       parts: _wa_sh_sides },
    padding:      { pre: 'padding', post: '',      parts: _wa_sh_sides }
};

function _wa_box4(tok) {
    var n = tok.length;
    if (n < 1 || n > 4) return null;
    return [tok[0], tok[n > 1 ? 1 : 0], tok[n > 2 ? 2 : 0], tok[n > 3 ? 3 : (n > 1 ? 1 : 0)]];
}

// {longhand: value} for a shorthand keyframe value, or null when `prop` is no such shorthand
// or the value cannot be split (CSS-wide keywords, `var()`).
function _wa_expand_shorthand(prop, v) {
    var sh = _wa_shorthands[prop];
    if (!sh || v == null) return null;
    v = String(v).trim();
    if (!v || /^(inherit|initial|unset|revert|revert-layer)$/i.test(v) || /var\(/i.test(v)) return null;
    var out = {}, i;
    if (prop === 'borderRadius' && v.indexOf('/') >= 0) {
        var hv = _wa_split_top(v, '/');
        if (hv.length !== 2) return null;
        var h = _wa_box4(_wa_split_top(hv[0], ' ')), w = _wa_box4(_wa_split_top(hv[1], ' '));
        if (!h || !w) return null;
        for (i = 0; i < 4; i++) {
            out[sh.pre + sh.parts[i] + sh.post] = h[i] === w[i] ? h[i] : h[i] + ' ' + w[i];
        }
        return out;
    }
    var b = _wa_box4(_wa_split_top(v, ' '));
    if (!b) return null;
    for (i = 0; i < 4; i++) out[sh.pre + sh.parts[i] + sh.post] = b[i];
    return out;
}

// The effect's keyframes with every shorthand replaced by its longhands.
function _wa_expanded_kfs(effect) {
    var src = (effect && effect._keyframes) || [], out = [];
    for (var i = 0; i < src.length; i++) {
        var o = {};
        for (var k in src[i]) {
            var ex = (k === 'offset' || k === 'easing' || k === 'composite') ? null : _wa_expand_shorthand(k, src[i][k]);
            if (ex) { for (var l in ex) o[l] = ex[l]; } else { o[k] = src[i][k]; }
        }
        out.push(o);
    }
    return out;
}

function _wa_gcd(a, b) { return b ? _wa_gcd(b, a % b) : a; }

// CSS Backgrounds 3 §3.9 `<bg-size>`: the lists repeat to their least common multiple, a layer
// is `cover | contain | <w> [<h>]`, a missing height is `auto`; `auto` against a length (and
// a keyword against anything else) does not interpolate. null = not interpolable.
function _wa_lerp_bg_size(from, to, t) {
    var la = _wa_split_top(from, ','), lb = _wa_split_top(to, ',');
    var n = la.length * lb.length / _wa_gcd(la.length, lb.length), out = [];
    function layer(s) {
        var tk = _wa_split_top(s, ' ');
        if (tk.length === 1 && tk[0] !== 'cover' && tk[0] !== 'contain') tk.push('auto');
        return tk;
    }
    for (var i = 0; i < n; i++) {
        var a = layer(la[i % la.length]), b = layer(lb[i % lb.length]);
        if (a.length !== 2 || b.length !== 2) {
            if (a.join(' ') !== b.join(' ')) return null;
            out.push(a.join(' '));
            continue;
        }
        var r = _wa_motion_lerp_tokens(a.join(' '), b.join(' '), t, false);
        if (r == null) return null;
        out.push(r);
    }
    return out.join(', ');
}

// One `<shadow>`: {inset, color (string|null), len[]}; null when it is not plain enough to
// interpolate (`calc()` lengths, two colours, too few/many lengths).
function _wa_parse_shadow(s, maxLen) {
    var inset = false, color = null, len = [], tk = _wa_split_top(s, ' ');
    for (var i = 0; i < tk.length; i++) {
        if (tk[i].toLowerCase() === 'inset') inset = true;
        else if (_wa_motion_num(tk[i])) len.push(tk[i]);
        else if (/^calc\(/i.test(tk[i]) || color !== null) return null;
        else color = tk[i];
    }
    if (len.length < 2 || len.length > maxLen) return null;
    return { inset: inset, color: color, len: len };
}

// CSS Backgrounds 3 §7.2: a shorter list is padded with transparent, zero-length shadows of the
// other side's `inset`-ness; every pair must agree on `inset`; a missing colour is
// `currentcolor` and only meets another missing one.
function _wa_lerp_shadow_list(prop, from, to, t) {
    var maxLen = prop === 'textShadow' ? 3 : 4;
    function list(v) {
        v = String(v).trim();
        if (v === 'none') return [];
        var parts = _wa_split_top(v, ','), out = [];
        for (var i = 0; i < parts.length; i++) {
            var sh = _wa_parse_shadow(parts[i], maxLen);
            if (!sh) return null;
            out.push(sh);
        }
        return out;
    }
    var fa = list(from), fb = list(to);
    if (!fa || !fb) return null;
    var n = Math.max(fa.length, fb.length), out = [];
    function zero(like) { return { inset: like.inset, color: 'rgba(0, 0, 0, 0)', len: [] }; }
    for (var i = 0; i < n; i++) {
        var a = fa[i] || zero(fb[i]), b = fb[i] || zero(fa[i]);
        if (a.inset !== b.inset) return null;
        var col = '';
        if (a.color !== null || b.color !== null) {
            if (a.color === null || b.color === null) return null;
            col = _wa_motion_lerp_color(a.color, b.color, t);
            if (col == null) return null;
        }
        var lens = [];
        for (var j = 0; j < maxLen; j++) {
            var l = _wa_motion_lerp_tokens(a.len[j] || '0px', b.len[j] || '0px', t, false);
            if (l == null) return null;
            lens.push(l);
        }
        out.push((col ? col + ' ' : '') + lens.join(' ') + (a.inset ? ' inset' : ''));
    }
    return out.length ? out.join(', ') : 'none';
}

// The interpolation of the properties whose value is a list (`background-size`, shadows): the
// value, null when the pair does not interpolate, undefined when `prop` is no such property.
function _wa_motion_seq_try(prop, from, to, t) {
    from = String(from).trim(); to = String(to).trim();
    if (prop === 'backgroundSize') return _wa_lerp_bg_size(from, to, t);
    if (prop === 'boxShadow' || prop === 'textShadow') return _wa_lerp_shadow_list(prop, from, to, t);
    return undefined;
}

// CSS Properties and Values API §5 / Web Animations: a registered custom property animates
// by the type of its `syntax` (BUG-1504). `_wa_custom_kind` reads the registration: a single
// type (`<length>`, `<color>`, `<transform-list>`, …), optionally a `+` (space) / `#` (comma)
// list. Alternatives (`<a> | <b>`), `*` and the non-interpolable types give null — the
// caller keeps the generic string path.
var _wa_custom_scalar_types = {
    length: 1, number: 1, percentage: 1, 'length-percentage': 1, integer: 1, angle: 1,
    time: 1, resolution: 1, flex: 1
};

function _wa_custom_kind_of(m) {
    var leaf = _wa_custom_scalar_types[m[1]] ? 'scalar'
        : m[1] === 'color' ? 'color'
        : (m[1] === 'transform-function' || m[1] === 'transform-list') ? m[1] : null;
    if (!leaf) return null;
    // A transform-list is already space separated by itself; it takes no list multiplier.
    if (leaf !== 'scalar' && leaf !== 'color' && m[2]) return null;
    return { leaf: leaf, integer: m[1] === 'integer', sep: m[2] === '+' ? ' ' : m[2] === '#' ? ',' : '' };
}

// Does `text` look like a value of `kind` (every list item a dimension / colour / function)?
function _wa_custom_fits(kind, text) {
    var items = kind.sep ? _wa_split_top(String(text).trim(), kind.sep) : [String(text).trim()];
    if (!items.length) return false;
    for (var i = 0; i < items.length; i++) {
        var it = items[i];
        if (kind.leaf === 'scalar' ? !/^(?:[+-]?(?:\d|\.\d)|calc\()/i.test(it)
            : kind.leaf === 'color' ? !_wa_color_rgba(it)
            : !/^(?:none$|[a-z0-9-]+\()/i.test(it)) return false;
    }
    return true;
}

// `samples` (the values about to be interpolated) pick the alternative of a `<a> | <b>`
// syntax that both of them belong to; without a common one the pair is discrete.
function _wa_custom_kind(name, samples) {
    var def = null;
    try { def = CSS._getRegisteredProperties()[name]; } catch (e) { return null; }
    var s = def && typeof def.syntax === 'string' ? def.syntax.trim() : '';
    var m = /^<([a-z-]+)>([+#]?)$/.exec(s);
    if (m) return _wa_custom_kind_of(m);
    if (!samples || s.indexOf('|') < 0) return null;
    var alts = s.split('|');
    for (var a = 0; a < alts.length; a++) {
        var am = /^<([a-z-]+)>([+#]?)$/.exec(alts[a].trim());
        var kind = am && _wa_custom_kind_of(am);
        if (!kind) continue;
        var all = true;
        for (var i = 0; i < samples.length; i++) { if (!_wa_custom_fits(kind, samples[i])) { all = false; break; } }
        if (all) return kind;
    }
    return null;
}

// `em` / `rem` in a custom-property keyframe are font-relative: the interpolation works on the
// target's computed lengths (CSS Properties and Values §5, computed value of `<length>`).
function _wa_custom_font_lengths(target, v) {
    if (typeof v !== 'string' || !/\d(?:r?em)\b/i.test(v) || !target) return v;
    var em, rem;
    try {
        em = parseFloat(getComputedStyle(target).fontSize);
        rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
    } catch (e) { return v; }
    return v.replace(/([+-]?(?:\d+\.?\d*|\.\d+))(rem|em)\b/gi, function (_m, n, u) {
        var base = u.toLowerCase() === 'em' ? em : rem;
        return isNaN(base) ? _m : (+(parseFloat(n) * base).toFixed(6)) + 'px';
    });
}

// The value of the registered custom property `name` of `nid` with the element's running CSS
// animations applied; unregistered properties (discrete, no syntax to interpolate by) and
// elements without an animation keep the snapshot's `base`.
function _wa_custom_css_anim(nid, name, base) {
    if (base === '') return base;
    var regs = __lumen_C._lumen_registered_properties;
    if (!regs || !regs.has(name)) return base;
    return _wa_gap_an_value(nid, name, base, base);
}

function _wa_custom_color_text(c) {
    var rgb = c[0] + ', ' + c[1] + ', ' + c[2];
    return c[3] === 255 ? 'rgb(' + rgb + ')' : 'rgba(' + rgb + ', ' + (+(c[3] / 255).toFixed(3)) + ')';
}

function _wa_custom_leaf_interp(kind, a, b, t) {
    if (a === b) return a;
    if (kind.leaf === 'color') {
        var ca = _wa_color_rgba(a), cb = _wa_color_rgba(b);
        if (!ca || !cb) return t < 0.5 ? a : b;
        // CSS Color 4 §12.3: premultiplied, so a translucent end weighs by its alpha.
        return _wa_mix_rgba(ca, cb, t);
    }
    if (kind.leaf === 'scalar') {
        // `10px` against `20%` (or a `calc()` of both): a sum of a percentage and a length.
        var pa = /[%]|calc\(/i.test(a + b) ? _wa_lp_parse(a) : null, pb = pa ? _wa_lp_parse(b) : null;
        if (pa && pb && (pa.pct !== 0 || pb.pct !== 0)) {
            return _wa_lp_fmt({ pct: pa.pct + (pb.pct - pa.pct) * t, px: pa.px + (pb.px - pa.px) * t });
        }
        var r = _wa_lerp_scalar(a, b, t);
        if (kind.integer && !isNaN(parseFloat(r))) return String(Math.round(parseFloat(r)));
        return r;
    }
    return _wa_lerp_transform(a, b, t);
}

// Interpolate two values of the registered custom property `name`; undefined = not handled
// here (the generic path takes it).
function _wa_custom_interp(name, from, to, t) {
    from = String(from).trim(); to = String(to).trim();
    var kind = _wa_custom_kind(name, [from, to]);
    if (!kind) return undefined;
    if (!kind.sep) {
        // A plain scalar pair is the generic path's; one mixing `%` and lengths needs the sum form.
        if (kind.leaf === 'scalar' && !/%|calc\(/i.test(from + to)) return undefined;
        return _wa_custom_leaf_interp(kind, from, to, t);
    }
    var la = _wa_split_top(from, kind.sep), lb = _wa_split_top(to, kind.sep);
    // Lists of different lengths do not interpolate: discrete (Values 4 §4.3.2).
    if (la.length !== lb.length) return t < 0.5 ? from : to;
    var out = [];
    for (var i = 0; i < la.length; i++) out.push(_wa_custom_leaf_interp(kind, la[i], lb[i], t));
    return out.join(kind.sep === ',' ? ', ' : ' ');
}

function _wa_custom_leaf_composite(kind, under, v, mode) {
    if (kind.leaf === 'color') {
        var c = _wa_color_rgba(_wa_composite_color(under, v));
        return c ? _wa_custom_color_text(c) : v;
    }
    if (kind.leaf === 'scalar') return _wa_composite_scalar(under, v);
    // `<transform-function>`: the two functions sum; a list adds by concatenation and
    // accumulates by summing the paired functions.
    return _wa_composite_transform(under, v, kind.leaf === 'transform-function' ? 'accumulate' : mode);
}

// `add` / `accumulate` of `v` onto `under` for a registered custom property; undefined = not
// handled here.
function _wa_custom_composite(name, under, v, mode) {
    under = String(under).trim(); v = String(v).trim();
    var kind = _wa_custom_kind(name, [under, v]);
    if (!kind) return undefined;
    if (!kind.sep) return _wa_custom_leaf_composite(kind, under, v, mode);
    var ua = _wa_split_top(under, kind.sep), va = _wa_split_top(v, kind.sep);
    if (ua.length !== va.length) return v;
    var out = [];
    for (var i = 0; i < ua.length; i++) out.push(_wa_custom_leaf_composite(kind, ua[i], va[i], mode));
    return out.join(kind.sep === ',' ? ', ' : ' ');
}

// Index of the iteration the effect currently sits in (Web Animations §4.8.4 current
// iteration): what `iterationComposite: accumulate` multiplies the last keyframe by.
function _wa_current_iteration(effect) {
    var anim = effect._animation, t = effect._timing;
    if (!anim || anim.effect !== effect || anim.currentTime == null) return 0;
    var dur = +t.duration || 0, el = anim.currentTime - (+t.delay || 0);
    if (el < 0 || dur <= 0) return 0;
    var it = t.iterations == null ? 1 : +t.iterations;
    if (isFinite(it) && el >= dur * it) return Math.max(0, Math.ceil(it) - 1);
    return Math.floor(el / dur);
}

// Interpolate a single CSS property value between two string values.
function _wa_interp_prop(prop, from, to, t) {
    from = _wa_canon_prop(prop, from); to = _wa_canon_prop(prop, to);
    var lp = _wa_lp_interp(prop, from, to, t);
    if (lp != null) return lp;
    var r = _wa_interp_prop_raw(prop, from, to, t);
    return typeof r === 'string' ? _wa_motion_clamp(prop, r) : r;
}

function _wa_interp_prop_raw(prop, from, to, t) {
    if (from === to) return from;
    if (prop.charAt(0) === '-') {
        var cu = _wa_custom_interp(prop, from, to, t);
        if (cu !== undefined) return cu;
    }
    // `normal` spacing is 0 for interpolation (CSS Text 3 §8.1, §8.2).
    if (prop === 'letterSpacing' || prop === 'wordSpacing') {
        if (from === 'normal') from = '0px';
        if (to === 'normal') to = '0px';
    }
    if (_wa_gap_prop_re.test(prop)) return _wa_gap_interp(prop, from, to, t);
    if (_wa_color_props[prop]) return _wa_lerp_color(from, to, t);
    if (prop === 'opacity') {
        var fa2 = parseFloat(from), fb2 = parseFloat(to);
        if (!isNaN(fa2) && !isNaN(fb2)) return String(+(fa2+(fb2-fa2)*t).toFixed(6));
    }
    if (prop === 'transform') return _wa_lerp_transform(from, to, t);
    if (prop === 'dynamicRangeLimit') return _wa_lerp_dynamic_range_limit(from, to, t);
    var seq = _wa_motion_seq_try(prop, from, to, t);
    if (seq !== undefined) return seq == null ? (t < 0.5 ? from : to) : seq;
    // `10px 20px` (an elliptical radius, a position pair): component-wise.
    if (/\s/.test(String(from).trim()) && /\s/.test(String(to).trim()) && !/[(,]/.test(from + to)) {
        var tk = _wa_motion_lerp_tokens(from, to, t, false);
        return tk == null ? (t < 0.5 ? from : to) : tk;
    }
    return _wa_lerp_scalar(from, to, t);
}

// Web Animations §5.4.2 composite operations. `under` is the underlying value
// (the target's own inline / computed value before this animation painted
// anything), `v` the keyframe value. Only `add` and `accumulate` reach here;
// `replace` never calls in. Value types the shim cannot combine (mixed units,
// keywords) fall back to `replace`, i.e. the keyframe value itself.
function _wa_unit(v) {
    var m = String(v).trim().match(/^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?(.*)$/i);
    return m ? m[1].trim() : '';
}

function _wa_transform_fns(s) { return (s && s !== 'none') ? (s.match(/\w+\([^)]*\)/g) || []) : []; }

function _wa_composite_transform(under, v, mode) {
    var ua = _wa_transform_fns(under), va = _wa_transform_fns(v);
    if (!ua.length && !va.length) return 'none';
    if (!ua.length) return va.join(' ');
    if (!va.length) return ua.join(' ');
    if (mode === 'accumulate' && ua.length === va.length) {
        var out = [];
        for (var i = 0; i < ua.length; i++) {
            var fa = _wa_parse_tfn(ua[i]), fb = _wa_parse_tfn(va[i]);
            if (fa && fb && fa.name === 'matrix' && fb.name === 'matrix' && fa.args.length === 6 && fb.args.length === 6) {
                // Accumulating matrices needs decomposition; a singular
                // operand cannot be decomposed, so the keyframe value stands.
                var da = fa.args[0] * fa.args[3] - fa.args[1] * fa.args[2];
                var db = fb.args[0] * fb.args[3] - fb.args[1] * fb.args[2];
                if (Math.abs(da) < 1e-9 || Math.abs(db) < 1e-9) return va.join(' ');
            }
            if (!fa || !fb || fa.name !== fb.name || fa.args.length !== fb.args.length ||
                fa.name === 'matrix' || fa.name === 'matrix3d' || fa.name === 'rotate3d') { out = null; break; }
            var scale = fa.name.indexOf('scale') === 0;
            var args = [];
            for (var j = 0; j < fa.args.length; j++) {
                var x = parseFloat(fa.args[j]), y = parseFloat(fb.args[j]);
                if (isNaN(x) || isNaN(y)) { out = null; break; }
                var unit = _wa_unit(fa.args[j]) || _wa_unit(fb.args[j]);
                args.push((scale ? x + y - 1 : x + y) + unit);
            }
            if (!out) break;
            out.push(fa.name + '(' + args.join(', ') + ')');
        }
        if (out) return out.join(' ');
    }
    return ua.join(' ') + ' ' + va.join(' ');
}

function _wa_composite_scalar(under, v) {
    // `100%` + `50px` is `calc(100% + 50px)` (a <length-percentage> sum, Values 4 §10).
    var lu = _wa_lp_parse(under), lv = _wa_lp_parse(v);
    if (lu && lv) {
        var sum = { pct: lu.pct + lv.pct, px: lu.px + lv.px };
        if (sum.pct !== 0 && sum.px !== 0) return _wa_lp_fmt(sum);
    }
    var nu = parseFloat(under), nv = parseFloat(v);
    if (isNaN(nu) || isNaN(nv)) return v;
    var uu = _wa_unit(under), uv = _wa_unit(v);
    if (uu !== uv && uu !== '' && uv !== '') return v;
    return String(+(nu + nv).toFixed(6)) + (uv || uu);
}

function _wa_composite_color(under, v) {
    var cu = _wa_parse_color(under), cv = _wa_parse_color(v);
    if (!cu || !cv) return v;
    function ad(x, y) { return Math.max(0, Math.min(255, x + y)); }
    var al = ad(cu[3], cv[3]);
    var rgb = ad(cu[0], cv[0]) + ',' + ad(cu[1], cv[1]) + ',' + ad(cu[2], cv[2]);
    return al === 255 ? 'rgb(' + rgb + ')' : 'rgba(' + rgb + ',' + (al / 255).toFixed(4) + ')';
}

function _wa_composite_value(prop, under, v, mode) {
    if (mode !== 'add' && mode !== 'accumulate') return v;
    if (under == null || under === '') return v;
    if (prop.charAt(0) === '-') {
        var cc = _wa_custom_composite(prop, under, v, mode);
        if (cc !== undefined) return cc;
    }
    if (prop === 'textIndent') return _wa_composite_text_indent(under, v);
    if (prop === 'transform') return _wa_composite_transform(under, v, mode);
    if (_wa_color_props[prop]) return _wa_composite_color(under, v);
    return _wa_composite_scalar(under, v);
}

// Properties that never take part in an implicit ("neutral") keyframe: the transform
// interpolator has no form for the computed `matrix()` the element would offer as underlying
// value, so their missing end keeps the old behaviour (hold the specified keyframe).
var _wa_no_neutral_re = /^(transform|translate|rotate|scale)$/;

// Web Animations 1 §5.4.4 "neutral keyframe": the properties whose own keyframes miss the 0%
// or the 100% end, so that end takes the element's underlying value. Gap-decoration
// properties already read the computed value; they are not excluded.
function _wa_neutral_props(effect) {
    var kfs = _wa_expanded_kfs(effect), props = _wa_effect_props(effect), out = {};
    for (var pr in props) {
        if (_wa_no_neutral_re.test(pr)) continue;
        var has0 = false, has1 = false;
        for (var i = 0; i < kfs.length; i++) {
            if (!(pr in kfs[i])) continue;
            if (kfs[i].offset <= 0) has0 = true;
            if (kfs[i].offset >= 1) has1 = true;
        }
        if (!has0 || !has1) out[pr] = true;
    }
    return out;
}

// Compute the per-property interpolated styles for a KeyframeEffect at progress p. Every
// property runs along its own keyframes — the ones that name it (Web Animations 1 §5.4.3) —
// and a missing 0%/100% keyframe is the underlying value.
function _wa_compute_at_p(effect, p) {
    var kfs = _wa_expanded_kfs(effect);
    if (!kfs.length) return {};
    var props = {}, ki, k;
    for (ki = 0; ki < kfs.length; ki++) {
        for (k in kfs[ki]) {
            if (k !== 'offset' && k !== 'easing' && k !== 'composite') props[k] = true;
        }
    }
    var result = {};
    var under = effect._underlying || {};
    // Gap-decoration values are resolved (keywords, currentcolor) before they meet
    // the interpolator.
    function val(kf, prop) {
        var mode = (kf.composite && kf.composite !== 'auto') ? kf.composite : (effect.composite || 'replace');
        var raw = _wa_gap_prop_re.test(prop) ? kf[prop] : _wa_wide_resolve(effect.target, prop, kf[prop]);
        if (prop.charAt(0) === '-' && prop.charAt(1) === '-') raw = _wa_custom_font_lengths(effect.target, raw);
        var v = _wa_composite_value(prop, under[prop], _wa_canon_prop(prop, raw), mode);
        return _wa_gap_prop_re.test(prop) ? _wa_gap_resolve(effect, prop, v) : _wa_canon_prop(prop, v);
    }
    var iterComp = effect.iterationComposite === 'accumulate' ? _wa_current_iteration(effect) : 0;
    var ends = {};
    for (var prop in props) {
        var list = [];
        for (ki = 0; ki < kfs.length; ki++) { if (prop in kfs[ki]) list.push(kfs[ki]); }
        if (iterComp > 0) ends[prop] = val(list[list.length - 1], prop);
        var base = under[prop];
        if (_wa_no_neutral_re.test(prop)) base = '';
        else if (_wa_gap_prop_re.test(prop) && base) base = _wa_gap_resolve(effect, prop, base);
        if (base != null && base !== '') {
            var imp;
            if (list[0].offset > 0) {
                imp = { offset: 0, easing: 'linear', composite: 'replace' };
                imp[prop] = base;
                list.unshift(imp);
            }
            if (list[list.length - 1].offset < 1) {
                imp = { offset: 1, easing: 'linear', composite: 'replace' };
                imp[prop] = base;
                list.push(imp);
            }
        }
        var n = list.length, from = list[0], to = list[n - 1];
        // Before the first / after the last keyframe the value holds, except where that
        // keyframe sits on the 0%/100% edge and an overshooting timing easing extrapolates
        // the first/last interval (Web Animations §5.3.3).
        if (n > 1) {
            if (p < list[0].offset) {
                if (list[0].offset <= 0) to = list[1]; else to = from;
            } else if (p > list[n - 1].offset) {
                if (list[n - 1].offset >= 1) from = list[n - 2]; else from = to;
            } else {
                for (var i = 0; i < n - 1; i++) {
                    if (list[i].offset <= p && list[i + 1].offset >= p) { from = list[i]; to = list[i + 1]; break; }
                }
            }
        }
        if (from === to) { result[prop] = val(from, prop); continue; }
        var span = to.offset - from.offset;
        // A non-linear keyframe easing is only defined on [0,1], so it still sees a clamped input.
        var lt = span < 1e-7 ? 1 : (p - from.offset) / span;
        var kfe = from.easing || 'linear';
        if (kfe !== 'linear' && !/^cubic-bezier\(/.test(kfe)) lt = Math.max(0, Math.min(1, lt));
        lt = _wa_ease(lt, kfe);
        result[prop] = _wa_interp_prop(prop, val(from, prop), val(to, prop), lt);
    }
    // Web Animations 1 §5.4.5 iteration composite: every finished iteration adds the last
    // keyframe's value once more under the interpolated one.
    for (var ip in ends) {
        var cur = result[ip];
        for (var q = 0; q < iterComp; q++) cur = _wa_composite_value(ip, ends[ip], cur, 'accumulate');
        result[ip] = _wa_canon_prop(ip, cur);
    }
    return result;
}

// Phase test, separate from what gets painted (BUG-1192): true once `ct` is
// past the end of the active interval, whatever `fill` is.
function _wa_after_end(timing, ct) {
    var dur = +timing.duration || 0;
    var elapsed = ct - +(timing.delay || 0);
    if (elapsed < 0) return false;
    if (dur <= 0) return true;
    var it = timing.iterations;
    if (it === Infinity || it == null) return false;
    return elapsed >= dur * (+it || 1);
}

// Directed, eased progress of the last frame of the active interval — what
// `fill: forwards|both` leaves on screen (honours iterations and direction).
function _wa_end_progress(timing) {
    var it = timing.iterations;
    var maxIter = (it == null) ? 1 : (+it || 1);
    var frac = maxIter % 1;
    var iterProg = frac === 0 ? 1 : frac;
    var iterIdx = frac === 0 ? maxIter - 1 : Math.floor(maxIter);
    var dir = timing.direction || 'normal';
    var isOdd = iterIdx % 2 === 1;
    var d = iterProg;
    if      (dir === 'reverse')           d = 1 - iterProg;
    else if (dir === 'alternate')         d = isOdd ? 1 - iterProg : iterProg;
    else if (dir === 'alternate-reverse') d = isOdd ? iterProg : 1 - iterProg;
    return _wa_ease(Math.max(0, Math.min(1, d)), timing.easing || 'linear');
}

// Compute the iteration progress [0,1] from animation timing and currentTime.
function _wa_iter_progress(timing, ct) {
    var dur = +timing.duration || 0;
    var delay = +(timing.delay || 0);
    var elapsed = ct - delay;
    var fill = timing.fill || 'auto';
    if (elapsed < 0) {
        return (fill === 'backwards' || fill === 'both') ? 0 : -1;
    }
    // A zero-length active interval is over as soon as the delay is: the
    // animation must reach `finished` (and resolve `finished`) like any other,
    // not stay `running` at progress 1 forever (found with BUG-670).
    if (dur <= 0) return (fill === 'forwards' || fill === 'both') ? _wa_end_progress(timing) : -2;
    var maxIter = (timing.iterations === Infinity || timing.iterations == null) ? Infinity : +(timing.iterations) || 1;
    var totalDur = maxIter === Infinity ? Infinity : dur * maxIter;
    if (totalDur !== Infinity && elapsed >= totalDur) {
        return (fill === 'forwards' || fill === 'both') ? _wa_end_progress(timing) : -2;
    }
    var iterFloor = Math.floor(elapsed / dur);
    var iterProg = (elapsed % dur) / dur;
    var dir = timing.direction || 'normal';
    var isOdd = iterFloor % 2 === 1;
    var directed = iterProg;
    if      (dir === 'reverse')           directed = 1 - iterProg;
    else if (dir === 'alternate')         directed = isOdd ? 1 - iterProg : iterProg;
    else if (dir === 'alternate-reverse') directed = isOdd ? iterProg : 1 - iterProg;
    return _wa_ease(Math.max(0, Math.min(1, directed)), timing.easing || 'linear');
}

// KeyframeEffect constructor (Web Animations §5.1).
function KeyframeEffect(target, keyframes, options) {
    this.target = target || null;
    this._keyframes = _wa_normalize_keyframes(keyframes);
    var opts = (typeof options === 'number') ? { duration: options } : (options || {});
    this._timing = {
        duration:       opts.duration     != null  ? +opts.duration       : 0,
        delay:          +(opts.delay      || 0),
        endDelay:       +(opts.endDelay   || 0),
        fill:           opts.fill         || 'auto',
        iterationStart: +(opts.iterationStart || 0),
        iterations:     opts.iterations   != null  ? opts.iterations      : 1,
        easing:         opts.easing       || 'linear',
        direction:      opts.direction    || 'normal',
    };
    this.composite          = opts.composite          || 'replace';
    this.iterationComposite = opts.iterationComposite || 'replace';
    this.pseudoElement      = opts.pseudoElement      || null;
}
KeyframeEffect.prototype.getTiming    = function() { return Object.assign({}, this._timing); };
KeyframeEffect.prototype.updateTiming = function(t) { Object.assign(this._timing, t); };
KeyframeEffect.prototype.getKeyframes = function() { return this._keyframes.slice(); };
KeyframeEffect.prototype.setKeyframes = function(kf) { this._keyframes = _wa_normalize_keyframes(kf); };

// Web Animations §5.4.1 `getComputedTiming()` — the *computed* timing, as
// opposed to `getTiming()`'s *specified* one (BUG-670): `duration: 'auto'`
// and `fill: 'auto'` resolved, plus the derived `activeDuration`/`endTime`
// and the time-dependent `localTime`/`progress`/`currentIteration`, which
// follow §4.6–4.10 against the owning animation's current time. An effect
// no animation owns has no local time, so those three are null.
//
// `duration` resolves `'auto'` to 0 — the §4.5 intrinsic iteration duration
// of a monotonic timeline; a scroll-driven timeline's intrinsic duration is
// not modelled by this shim.
Object.defineProperty(KeyframeEffect.prototype, 'getComputedTiming', {
    value: function() {
        var t = this._timing;
        var duration = +t.duration;
        if (isNaN(duration)) duration = 0;
        var iterations = (t.iterations == null) ? 1 : +t.iterations;
        var delay = +t.delay || 0, endDelay = +t.endDelay || 0;
        var iterationStart = +t.iterationStart || 0;
        var fill = (t.fill === 'auto' || !t.fill) ? 'none' : t.fill;
        var activeDuration = (duration === 0 || iterations === 0) ? 0 : duration * iterations;
        var endTime = Math.max(delay + activeDuration + endDelay, 0);
        var anim = this._animation;
        var localTime = (anim && anim.effect === this) ? anim.currentTime : null;
        var out = {
            delay: delay, endDelay: endDelay, fill: fill,
            iterationStart: iterationStart, iterations: iterations,
            duration: duration, direction: t.direction || 'normal',
            easing: t.easing || 'linear',
            activeDuration: activeDuration, endTime: endTime,
            localTime: localTime, progress: null, currentIteration: null,
        };
        if (localTime === null) return out;
        // §4.6.2 phases. The animation direction is backwards only for a
        // negative playback rate.
        var backwards = anim.playbackRate < 0;
        var beforeActive = Math.max(Math.min(delay, endTime), 0);
        var activeAfter = Math.max(Math.min(delay + activeDuration, endTime), 0);
        var phase = 'active';
        if (localTime < beforeActive || (backwards && localTime === beforeActive)) phase = 'before';
        else if (localTime > activeAfter || (!backwards && localTime === activeAfter)) phase = 'after';
        // §4.8.3 active time.
        var activeTime = null;
        if (phase === 'before') {
            if (fill === 'backwards' || fill === 'both') activeTime = Math.max(localTime - delay, 0);
        } else if (phase === 'active') {
            activeTime = localTime - delay;
        } else if (fill === 'forwards' || fill === 'both') {
            activeTime = Math.max(Math.min(localTime - delay, activeDuration), 0);
        }
        if (activeTime === null) return out;
        // §4.9.1 overall progress, §4.9.2 simple iteration progress.
        var overall;
        if (duration === 0) overall = (phase === 'before') ? iterationStart : iterationStart + iterations;
        else overall = activeTime / duration + iterationStart;
        var simple = (overall === Infinity) ? iterationStart % 1 : overall % 1;
        if (simple === 0 && (phase === 'active' || phase === 'after') &&
                activeTime === activeDuration && iterations !== 0) {
            simple = 1;
        }
        // §4.9.4 current iteration.
        var current;
        if (phase === 'after' && iterations === Infinity) current = Infinity;
        else if (simple === 1) current = Math.floor(overall) - 1;
        else current = Math.floor(overall);
        // §4.10.1 directed progress, then the effect's timing function.
        var dir = out.direction;
        var forwards = dir === 'normal' ||
            ((dir === 'alternate' || dir === 'alternate-reverse') &&
             (current === Infinity || (current % 2 === 0) === (dir === 'alternate')));
        var directed = forwards ? simple : 1 - simple;
        out.currentIteration = current;
        out.progress = _wa_ease(directed, out.easing);
        return out;
    },
    writable: true, configurable: true,
});

// Animation constructor (Web Animations §3.4).
// `Animation : EventTarget` (§5.3) — the three playback events (finish, cancel,
// remove) must reach `addEventListener` and not only the `on<type>` property,
// which is what BUG-808 was: a bare `addEventListener` call threw TypeError on
// the first line of every WPT setup that uses `EventWatcher`.
var _wa_anim_seq = 1;
function Animation(effect, timeline) {
    EventTarget.call(this);
    this._wid         = _wa_anim_seq++;
    this.id           = '';
    this.effect       = effect   || null;
    // Back-reference for `getComputedTiming()`, which needs the owning
    // animation's current time as the effect's local time (§4.6.1).
    if (effect && typeof effect === 'object') {
        Object.defineProperty(effect, '_animation',
            { value: this, writable: true, configurable: true });
    }
    this.timeline     = timeline || _wa_doc_timeline;
    this._startTime   = null;
    this._holdTime    = null;
    this._pbRate      = 1;
    this._state       = 'idle';   // idle | running | paused | finished
    this._replaceState = 'active'; // active | persisted | removed (§5.4)
    this._prevStyles  = {};
    this.onfinish     = null;
    this.oncancel     = null;
    this.onremove     = null;
    var self = this;
    this.ready    = Promise.resolve(self);
    this.finished = new Promise(function(res) { self._finishRes = res; });
    this._rafId   = null;
}
// Must precede every `Object.defineProperty(Animation.prototype, …)` below —
// replacing the prototype object afterwards would drop the accessors with it.
Animation.prototype = Object.create(EventTarget.prototype);
// Non-enumerable, like `constructor` on every real interface prototype:
// `web-animations/interfaces/Animation/style-change-events.html` builds one
// subtest per `Object.keys(Animation.prototype)` entry, so a plain assignment
// here invents a subtest named after an internal.
Object.defineProperty(Animation.prototype, 'constructor',
    { value: Animation, writable: true, configurable: true });

// Fire one playback event (Web Animations §4.4.3) at this animation.
// `EventTarget.prototype.dispatchEvent` runs the registered listeners and then
// the `on<type>` property, so both spellings work from one call site.
//
// The spec says «queue a task to fire an animation playback event», and the
// queueing is not a detail: WPT's own `EventWatcher` is armed AFTER the call
// that triggers the event (`new EventWatcher(t, anim, 'finish'); anim.finish();
// await watcher.wait_for('finish')`), so a synchronous dispatch arrives with no
// wait registered and the watcher fails it as «Not expecting event». The event
// object is still built now, so it carries the times as of the queueing.
// Written straight into `_lumen_timers` with `nesting: 0` rather than through
// setTimeout, for the same reason as `_ro_schedule_initial`: the §8.6 4 ms
// clamp must not apply.
// Non-enumerable — this is an internal, not an IDL member.
Object.defineProperty(Animation.prototype, '_fire', {
    value: function(type, currentTime) {
        var self = this;
        var ev = new AnimationPlaybackEvent(type, {
            currentTime:  (currentTime === undefined) ? this.currentTime : currentTime,
            timelineTime: this.timeline ? this.timeline.currentTime : null,
        });
        var deadline = _lumen_now_ms();
        // BUG-1041: «update animations and send events» precedes the rAF
        // callbacks of the same frame, so `_lumen_run_raf_callbacks` drains
        // this queue first; whichever of the two (task or frame) comes first
        // dispatches, the other finds `sent` set.
        var rec = { sent: false, run: function() {
            if (rec.sent) return;
            rec.sent = true;
            var at = _wa_pending_events.indexOf(rec);
            if (at >= 0) _wa_pending_events.splice(at, 1);
            self.dispatchEvent(ev);
        } };
        _wa_pending_events.push(rec);
        _lumen_timers.push({
            id: _lumen_timer_seq++,
            fn: function() { rec.run(); },
            deadline: deadline, interval: null, nesting: 0,
        });
        _lumen_request_wakeup(deadline);
    },
    writable: true, configurable: true,
});

Object.defineProperty(Animation.prototype, 'currentTime', {
    get: function() {
        if (this._holdTime !== null) return this._holdTime;
        if (this._startTime === null) return null;
        return (_wa_current_time - this._startTime) * this._pbRate;
    },
    set: function(v) {
        if (v == null) { this._holdTime = null; return; }
        this._holdTime = +v;
        if (this._state !== 'paused' && this._startTime !== null) {
            this._startTime = _wa_current_time - this._holdTime / this._pbRate;
            this._holdTime = null;
        }
        // A seek must be visible immediately, not just at the next RAF tick —
        // while `paused` (or `idle`/`finished`) nothing else will ever paint
        // it. See BUG-530.
        this._syncStyleAtCurrentTime();
        this._leaveFinishedIfSeekedBack();
    },
    configurable: true,
});
// §4.4.11 «update the finished state», the part a seek can trigger: a
// `finished` animation whose current time moved back before the end becomes
// `running` again, its `finished` promise is replaced and the next arrival at
// the end fires a new `finish` (BUG-861). Non-enumerable internal.
Object.defineProperty(Animation.prototype, '_leaveFinishedIfSeekedBack', {
    value: function() {
        var eff = this.effect, ct = this.currentTime;
        if (this._state !== 'finished' || !eff || ct === null || this._startTime === null) return;
        if (_wa_iter_progress(eff._timing, ct) === -2 || _wa_after_end(eff._timing, ct)) return;
        this._state = 'running';
        if (this._finishRes === null) {
            var self = this;
            this.finished = new Promise(function(res) { self._finishRes = res; });
        }
        if (_wa_animations.indexOf(this) < 0) _wa_animations.push(this);
        this._scheduleRaf();
    },
    writable: true, configurable: true,
});
Object.defineProperty(Animation.prototype, 'startTime', {
    get: function() { return this._startTime; },
    set: function(v) {
        this._startTime = (v == null) ? null : +v;
        this._holdTime  = null;
        if (this._startTime !== null && this._state === 'idle') this._state = 'running';
    },
    configurable: true,
});
Object.defineProperty(Animation.prototype, 'playbackRate', {
    get: function() { return this._pbRate; },
    set: function(v) { this._pbRate = +v || 1; },
    configurable: true,
});
Object.defineProperty(Animation.prototype, 'playState', {
    get: function() { return this._state; },
    configurable: true,
});
Object.defineProperty(Animation.prototype, 'pending', {
    get: function() { return false; },
    configurable: true,
});
// §5.4 "replace state" — active | persisted | removed. Read via `persist()`
// (→ persisted, exempting the animation from auto-removal) or by the engine
// itself when a higher-priority animation supersedes this one (→ removed,
// see `_wa_process_replacements`).
Object.defineProperty(Animation.prototype, 'replaceState', {
    get: function() { return this._replaceState; },
    configurable: true,
});

Animation.prototype.play = function() {
    var hold = this._holdTime !== null ? this._holdTime : (this._state === 'idle' ? 0 : null);
    if (hold !== null) {
        this._startTime = _wa_current_time - hold / this._pbRate;
        this._holdTime  = null;
    } else if (this._startTime === null) {
        this._startTime = _wa_current_time;
    }
    this._state = 'running';
    this._scheduleRaf();
    var idx = _wa_animations.indexOf(this);
    if (idx < 0) _wa_animations.push(this);
};

Animation.prototype.pause = function() {
    var ct = this.currentTime;
    this._holdTime  = ct !== null ? ct : 0;
    this._startTime = null;
    this._state     = 'paused';
    this._cancelRaf();
    // RAF is now dead, so the frame at the moment of pausing would otherwise
    // never be painted. See BUG-530.
    this._syncStyleAtCurrentTime();
};

Animation.prototype.cancel = function() {
    this._clearStyles();
    this._state     = 'idle';
    this._startTime = null;
    this._holdTime  = null;
    this._cancelRaf();
    var idx = _wa_animations.indexOf(this);
    if (idx >= 0) _wa_animations.splice(idx, 1);
    // §4.4.1: the cancel event carries a null current time by definition.
    this._fire('cancel', null);
};

Animation.prototype.finish = function() {
    var eff = this.effect;
    if (eff) {
        var t = eff._timing;
        var maxI = (t.iterations === Infinity || t.iterations == null) ? Infinity : +t.iterations || 1;
        this._holdTime = maxI === Infinity ? 0 : +t.duration * maxI;
    }
    this._state = 'finished';
    this._applyAtP(1);
    this._cancelRaf();
    this._onFinish();
    _wa_process_replacements(this);
};

Animation.prototype.reverse = function() {
    this._pbRate = -this._pbRate;
    this.play();
};

Animation.prototype.updatePlaybackRate = function(rate) {
    this._pbRate = +rate || 1;
};

// §5.5.5 `commitStyles()` — writes the effect's currently computed values as
// inline styles on its target, freezing the visual frame without needing the
// animation to keep running. Simplified relative to the spec: no shorthand
// expansion or logical-property resolution, since `KeyframeEffect` here only
// ever stores the longhand properties the author gave it.
Animation.prototype.commitStyles = function() {
    var eff = this.effect;
    if (!eff || !eff.target) {
        throw new DOMException('Animation.commitStyles: effect has no target', 'InvalidStateError');
    }
    var ct = this.currentTime;
    if (ct === null) {
        throw new DOMException('Animation.commitStyles: no current time', 'InvalidStateError');
    }
    var p = _wa_iter_progress(eff._timing, ct);
    var effectiveP;
    if (p === -2) {
        effectiveP = 1;
    } else if (p === -1) {
        var fillMode = (eff._timing && eff._timing.fill) || 'auto';
        if (fillMode !== 'backwards' && fillMode !== 'both') {
            throw new DOMException('Animation.commitStyles: effect is not in effect', 'InvalidStateError');
        }
        effectiveP = 0;
    } else {
        effectiveP = p;
    }
    var styles = _wa_compute_at_p(eff, effectiveP);
    for (var prop in styles) {
        try { eff.target.style[prop] = styles[prop]; } catch (e) { /* unsupported property — skip */ }
    }
};

// §5.4 `persist()` — exempts the animation from automatic removal by a
// later, higher-priority animation on the same (target, property) pair.
Animation.prototype.persist = function() {
    this._replaceState = 'persisted';
};

Animation.prototype._scheduleRaf = function() {
    if (this._rafId !== null) return;
    var self = this;
    this._rafId = requestAnimationFrame(function(ts) {
        self._rafId = null;
        self._tick(ts);
    });
};

Animation.prototype._cancelRaf = function() {
    if (this._rafId !== null) {
        cancelAnimationFrame(this._rafId);
        this._rafId = null;
    }
};

Animation.prototype._tick = function(now) {
    if (this._state !== 'running') return;
    var eff = this.effect;
    if (!eff) return;
    var ct = this.currentTime;
    if (ct === null) return;
    var p = _wa_iter_progress(eff._timing, ct);
    if (p === -2 || _wa_after_end(eff._timing, ct)) {
        // Past end — finished. `fill` only decides which frame stays and
        // whether the animation stays relevant (listed in getAnimations()).
        this._state = 'finished';
        if (p === -2) this._applyAtP(1); else this._applyAtP(p);
        var fillEnd = eff._timing.fill;
        var idx = _wa_animations.indexOf(this);
        if (idx >= 0 && fillEnd !== 'forwards' && fillEnd !== 'both') _wa_animations.splice(idx, 1);
        this._onFinish();
        _wa_process_replacements(this);
        return;
    }
    this._applyForIterProgress(p, eff);
    this._scheduleRaf();
};

// Paint the frame for an already-computed `_wa_iter_progress` result — shared
// between the RAF-driven `_tick` (running) and `_syncStyleAtCurrentTime`
// (paused/idle/finished seeks, BUG-530). `-1` ("before delay start") only
// paints when fill covers it; any other value is a progress in [0,1].
Animation.prototype._applyForIterProgress = function(p, eff) {
    if (p === -1) {
        var fillMode = (eff._timing && eff._timing.fill) || 'auto';
        if (fillMode === 'backwards' || fillMode === 'both') this._applyAtP(0);
    } else {
        this._applyAtP(p);
    }
};

// Re-paint the current frame outside the RAF loop — used by `pause()` and the
// `currentTime` setter, neither of which is followed by a `_tick` while the
// animation stays out of `running` state. Without this, a seek made while
// `paused` (the standard WPT pattern for deterministic sampling, see
// BUG-530) silently has no visual effect.
Animation.prototype._syncStyleAtCurrentTime = function() {
    var eff = this.effect;
    if (!eff) return;
    var ct = this.currentTime;
    if (ct === null) return;
    var p = _wa_iter_progress(eff._timing, ct);
    if (p === -2) { this._applyAtP(1); return; }
    this._applyForIterProgress(p, eff);
};

// Snapshot the target's own value of every animated property before this
// animation paints over it — the "underlying value" `add`/`accumulate` build
// on, and what `_clearStyles` puts back. Taken once per (re)start of painting.
function _wa_capture_underlying(anim, eff) {
    if (eff._underlying) return;
    var composites = eff.composite === 'add' || eff.composite === 'accumulate' ||
        eff._keyframes.some(function(k) { return k.composite === 'add' || k.composite === 'accumulate'; });
    var u = {}, tgt = eff.target, props = _wa_effect_props(eff), cs = null;
    var neutral = _wa_neutral_props(eff);
    for (var pr in props) {
        var iv = '';
        // A neutral keyframe is the computed value, not the author's inline text.
        // A custom property is not an IDL attribute of the declaration: it reads by name.
        var custom = pr.charAt(0) === '-';
        if (!neutral[pr]) { try { iv = custom ? tgt.style.getPropertyValue(pr) : tgt.style[pr]; } catch (e) {} }
        if (!iv && (composites || neutral[pr] || _wa_gap_prop_re.test(pr))) {
            try {
                if (!cs) cs = getComputedStyle(tgt);
                iv = custom ? cs.getPropertyValue(pr) : cs[pr];
            } catch (e) {}
        }
        if (!iv && neutral[pr]) { try { iv = custom ? tgt.style.getPropertyValue(pr) : tgt.style[pr]; } catch (e) {} }
        u[pr] = iv;
    }
    eff._underlying = u;
    anim._inlineBefore = {};
    for (var q in props) { try { anim._inlineBefore[q] = tgt.style[q]; } catch (e) {} }
}

Animation.prototype._applyAtP = function(p) {
    var eff = this.effect;
    if (!eff || !eff.target) return;
    // An effect on a pseudo-element paints nothing on its originating element: the values stay
    // in `_prevStyles`, which `getComputedStyle(el, pseudo)` reads (`_wa_pseudo_applied`).
    if (eff.pseudoElement) {
        this._prevStyles = _wa_compute_at_p(eff, p);
        return;
    }
    _wa_capture_underlying(this, eff);
    var styles = _wa_compute_at_p(eff, p);
    for (var prop in styles) {
        try { eff.target.style[prop] = styles[prop]; } catch(e) {}
    }
    this._prevStyles = styles;
};

// The value a script animation (`el.animate(…, { pseudoElement })`) gives property `camel` of
// the pseudo-element `pseudo` (`::name`) of node `nid`, or null when none applies. The later
// animation wins.
function _wa_pseudo_applied(nid, pseudo, camel) {
    var found = null;
    for (var i = 0; i < _wa_animations.length; i++) {
        var a = _wa_animations[i], e = a.effect;
        if (!e || e.pseudoElement !== pseudo || !e.target || e.target.__nid__ !== nid) continue;
        var ct = a.currentTime;
        if (ct === null) continue;
        // Sampled at the animation's current time (the frame loop has not ticked yet when a
        // script reads right after `ready`).
        var p = _wa_iter_progress(e._timing, ct);
        if (p === -2) continue;   // past the end without a forwards fill: no longer in effect
        if (p === -1) {
            var fill = (e._timing && e._timing.fill) || 'auto';
            if (fill !== 'backwards' && fill !== 'both') continue;
            p = 0;
        }
        var styles = _wa_compute_at_p(e, p);
        if (styles[camel] != null) found = String(styles[camel]);
    }
    return found;
}

Animation.prototype._clearStyles = function(keep) {
    var eff = this.effect;
    if (!eff || !eff.target) return;
    if (eff.pseudoElement) { this._prevStyles = {}; return; }
    var before = this._inlineBefore || {};
    for (var prop in this._prevStyles) {
        if (keep && keep[prop]) continue;
        try { eff.target.style[prop] = before[prop] || ''; } catch(e) {}
    }
    this._prevStyles = {};
    eff._underlying = null;
    this._inlineBefore = null;
};

Animation.prototype._onFinish = function() {
    this._fire('finish');
    if (typeof this._finishRes === 'function') { try { this._finishRes(this); } catch(e) {} this._finishRes = null; }
};

// §4.4.2 `remove` — dispatched when an animation is automatically replaced by
// `_wa_process_replacements` below. Non-enumerable for the same reason as
// `_fire`.
Object.defineProperty(Animation.prototype, '_onRemove', {
    value: function() { this._fire('remove'); },
    writable: true, configurable: true,
});

// Property names (excluding the `offset`/`easing`/`composite` control keys)
// animated by an effect's keyframes — used to find (target, property) pairs
// shared between two effects for §5.4 replacement.
function _wa_effect_props(effect) {
    var props = {};
    if (!effect || !effect._keyframes) return props;
    var kfs = _wa_expanded_kfs(effect);
    for (var i = 0; i < kfs.length; i++) {
        var kf = kfs[i];
        for (var p in kf) {
            if (p !== 'offset' && p !== 'easing' && p !== 'composite') props[p] = true;
        }
    }
    return props;
}

// resource://x-animations (MCP-TOTAL-S5d): the script-side animation model as a
// JSON array — one entry per played non-CSS Animation (`element.animate()` /
// `new Animation(...).play()`). CSS animations and transitions are NOT listed
// here: the shell's frame-loop schedulers own those and the shell arm lists
// them itself (a page that never called `getAnimations()` has no `_css`
// objects here at all). Read-only diagnostics: raw `_wa_animations` internals
// only — no style flush, no sync, no `getAnimations()` side effects. A
// finished animation without a forwards/both fill left the array already, so
// an empty page lists `[]`.
function _lumen_animations_dump() {
    return JSON.stringify(_wa_animations.filter(function(a) { return !a._css; }).map(function(a) {
        var eff = a.effect;
        var target = eff && eff.target;
        return {
            kind: 'script',
            node: target && target.__nid__ != null ? target.__nid__ : null,
            pseudo: (eff && eff.pseudoElement) || null,
            property: Object.keys(_wa_effect_props(eff)).join(','),
            state: a._state
        };
    }));
}

// resource://x-stylesheets (MCP-TOTAL-S5f): the document's stylesheets as a
// JSON array — one entry per `document.styleSheets` sheet (shadow-tree sheets
// belong to their ShadowRoot, so they are not listed here). Fields mirror what
// scripts see: `node` (owner nid), `href` (absolute for `<link>`, `null` for
// `<style>` — CSSStyleSheet.href), `disabled` (registry + BUG-1554 script
// verdicts), `media` (the owner's `media` attribute, `''` when absent), and
// `rules` — the top-level `cssRules` count from the CSSOM tree, so
// `insertRule`/`deleteRule` mutations are reflected. Read-only diagnostics:
// every read reconciles the registry with the DOM (BUG-493) but performs no
// style flush and touches nothing.
function _lumen_stylesheets_dump() {
    var idxs = _lumen_stylesheet_document_indices();
    var nids = _lumen_stylesheet_owner_nids();
    var out = [];
    for (var i = 0; i < idxs.length; i++) {
        var idx = idxs[i];
        var el = _lumen_make_element(nids[idx]);
        out.push({
            node: nids[idx],
            href: (el && el.tagName === 'LINK') ? el.href : null,
            disabled: _lumen_stylesheet_disabled(idx),
            media: el ? (el.getAttribute('media') || '') : '',
            rules: _lumen_cssom_children(false, idx, 0).length
        });
    }
    return JSON.stringify(out);
}

// §5.4 "replaceable animation": finished, not already persisted/removed, and
// driven by a timeline (a `null` timeline — a disconnected animation — can
// never be superseded, since it has no notion of "later").
function _wa_is_replaceable(anim) {
    // CSS animations and transitions are owned by markup, not by the replace algorithm.
    return !anim._css && anim._state === 'finished' &&
           anim._replaceState === 'active' &&
           anim.timeline != null &&
           !!(anim.effect && anim.effect.target);
}

// Supersede `anim`: mark it removed, drop the inline styles it had committed,
// take it out of the live registry and fire `remove` (§4.4.2).
function _wa_remove_replaced(anim, keep) {
    anim._replaceState = 'removed';
    anim._clearStyles(keep);
    var idx = _wa_animations.indexOf(anim);
    if (idx >= 0) _wa_animations.splice(idx, 1);
    anim._onRemove();
}

// §5.4 "remove replaced animations", run whenever `anim` becomes replaceable
// (i.e. finishes): every other replaceable animation on the same target that
// shares at least one animated property with `anim`'s effect is superseded.
// Priority is approximated by creation order (`_wid`) — an animation only
// supersedes older ones, never a peer that started after it.
function _wa_process_replacements(anim) {
    if (!_wa_is_replaceable(anim)) return;
    var target = anim.effect.target;
    var props = _wa_effect_props(anim.effect);
    for (var i = _wa_animations.length - 1; i >= 0; i--) {
        var other = _wa_animations[i];
        if (other === anim || other._wid > anim._wid) continue;
        if (!_wa_is_replaceable(other)) continue;
        if (other.effect.target !== target) continue;
        var otherProps = _wa_effect_props(other.effect);
        var shared = false;
        for (var p in otherProps) { if (props[p]) { shared = true; break; } }
        if (shared) _wa_remove_replaced(other, props);
    }
}

// element.animate() factory shortcut (Web Animations §3.3).
function _wa_element_animate(target, keyframes, options) {
    var eff  = new KeyframeEffect(target, keyframes, options);
    var anim = new Animation(eff, _wa_doc_timeline);
    anim.play();
    return anim;
}

// element.getAnimations() — the relevant animations targeting this element (and, with
// `{ subtree: true }`, its descendants and their pseudo-elements, in tree order).
function _wa_get_animations_for(target, options) {
    var out = [], subtree = !!(options && options.subtree);
    _wa_collect_animations(target, out, subtree);
    if (subtree) {
        var walk = function(el) {
            for (var c = el.firstElementChild; c; c = c.nextElementSibling) {
                _wa_collect_animations(c, out, true);
                walk(c);
            }
        };
        walk(target);
    }
    for (var i = 0; i < out.length; i++) _css_observe(out[i]);
    return out;
}

// The pseudo-elements of an element that can carry animations: `::before`/`::after`, the list
// item's `::marker` (CSS Lists L3 §3.1 — no snapshot entry unless the item generates a marker
// box, so the extra read answers "" for every other element), and for the root the
// `::view-transition` tree of the active transition — plus those of a finished one, so the
// animations they carried are dropped on the next sync.
var _wa_vt_seen = {};   // node index → { '::kind': true }
function _wa_pseudo_targets(el) {
    var list = ['::marker', '::before', '::after'];
    var nid = el && el.__nid__;
    if (nid != null && typeof _lumen_vt_pseudo_list === 'function') {
        var kinds = _lumen_vt_pseudo_list(nid);
        var seen = _wa_vt_seen[nid];
        if (!seen && kinds.length) seen = _wa_vt_seen[nid] = {};
        for (var i = 0; i < kinds.length; i++) seen['::' + kinds[i]] = true;
        for (var k in seen) list.push(k);
    }
    return list;
}

// One element's relevant animations (Web Animations §5.2.3 `getAnimations()`), then those of
// its `::before`/`::after` (and the view-transition tree).
function _wa_collect_animations(el, out, withPseudo) {
    _css_gen++;
    _wa_motion_tr_sync(el);
    var pe = withPseudo ? [null].concat(_wa_pseudo_targets(el)) : [null];
    for (var p = 0; p < pe.length; p++) {
        _wa_gap_an_sync(el, pe[p]);
        var mine = _wa_animations.filter(function(a) {
            if (!_wa_is_relevant(a)) return false;
            var e = _wa_eff(a);
            return e.target === el && (e.pseudoElement || null) === pe[p];
        });
        Array.prototype.push.apply(out, _wa_motion_order(mine));
    }
}

// An animation `getAnimations()` lists: an effect that is current or in effect. A CSS
// animation/transition judges that from its own clock, any other one from its play state.
function _wa_is_relevant(a) {
    if (!_wa_eff(a)) return false;
    if (a._css) return _css_relevant(a);
    if (a._state === 'idle') return false;
    // Web Animations §5.2.3: a finished script animation whose effect is past its end phase
    // and does not fill forwards is neither current nor in effect.
    var eff = a.effect, ct = a.currentTime;
    if (ct !== null && eff && eff._timing && !(a._pbRate < 0) && _wa_iter_progress(eff._timing, ct) === -2) {
        var fill = eff._timing.fill;
        return fill === 'forwards' || fill === 'both';
    }
    return true;
}

// The effect without the style flush the public getter of a CSS animation performs.
function _wa_eff(a) { return a._css ? a._eff : a.effect; }

// CSS Transitions L2 / CSS Animations L2 «animation composite order»: transitions first
// (by transition-property, then by creation), then CSS animations (in `animation-name` order),
// then every other animation in creation order.
function _wa_motion_order(list) {
    return list.map(function(a, i) { return { a: a, i: i }; }).sort(_wa_order_cmp).map(function(x) { return x.a; });
}

// Orders `{a, i}` pairs of one target (`i` — creation order): transitions, then the CSS
// animations still bound to their `animation-name`, then everything else — script animations
// and CSS animations a style change took off the markup (they are «free» once played again).
function _wa_order_cmp(x, y) {
    var rank = function(a) { return a._ctype === 't' ? 0 : (a._ctype === 'a' && !a._free ? 1 : 2); };
    var rx = rank(x.a), ry = rank(y.a);
    if (rx !== ry) return rx - ry;
    if (rx === 0 && x.a._cgen !== y.a._cgen) return x.a._cgen - y.a._cgen;
    if (rx === 0 && x.a._cprop !== y.a._cprop) return x.a._cprop < y.a._cprop ? -1 : 1;
    if (rx === 1 && x.a._cord !== y.a._cord) return x.a._cord - y.a._cord;
    return x.i - y.i;
}

// The element a CSS animation was created for — its place in `document.getAnimations()`'s order.
// Not `effect.target`: a script may replace an animation's effect with one that targets another
// element (Web Animations §5.2.3 sorts CSS animations by their owning element, and the WPT
// `pseudo element with replaced target does not affect animation ordering` holds that order).
function _wa_order_owner(a) {
    if (a._css) return { el: _lumen_make_element(a._nid), pseudo: a._pseudo || null };
    var e = _wa_eff(a);
    return { el: (e && e.target) || null, pseudo: (e && e.pseudoElement) || null };
}

// document.getAnimations() — every relevant animation on this document, element after element
// in tree order.
function _wa_doc_get_animations() {
    // One `getAnimations()` is one style change event: transitions it starts share a generation
    // and sort by property name, a transition a later call starts goes after them (CSS Transitions
    // L2 §2.2, WPT `getAnimations for CSS Transitions sort by transition generation`).
    _css_gen++;
    // A style change nobody read since is a transition too (see `_wa_motion_stale_seed`); its
    // call already flushed the style these reads compare against.
    var flushed = _wa_motion_stale_seed();
    for (var nid in _wa_motion_by_nid) _wa_motion_tr_sync({ __nid__: +nid }, flushed);
    _css_an_update_all();
    // A CSS animation is listed while its target is in the document (Web Animations §5.21); one a
    // style change took off the markup and a script played again outlives its element's removal.
    var live = _wa_animations.filter(function(a) {
        if (!_wa_is_relevant(a)) return false;
        var t = _wa_eff(a).target;
        return !(a._css && t && t.isConnected === false);
    });
    if (live.length > 1) {
        live = live.map(function(a, i) {
            var own = _wa_order_owner(a);
            return { a: a, i: i, el: own.el, pseudo: own.pseudo };
        }).sort(function(x, y) {
            var tx = x.el, ty = y.el;
            if (tx !== ty && tx && ty && tx.compareDocumentPosition) {
                var pos = tx.compareDocumentPosition(ty);
                if (pos & 4) return -1;      // ty follows tx
                if (pos & 2) return 1;       // ty precedes tx
            }
            if (tx === ty) {
                var pr = { '': 0, '::marker': 1, '::before': 2, '::after': 3 };
                var px = pr[x.pseudo || ''] || 0, py = pr[y.pseudo || ''] || 0;
                if (px !== py) return px - py;
                return _wa_order_cmp(x, y);
            }
            return x.i - y.i;
        }).map(function(x) { return x.a; });
    }
    for (var i = 0; i < live.length; i++) _css_observe(live[i]);
    return live;
}

// ── CSSANIM-MODEL: CSSAnimation / CSSTransition (CSS Animations L2 §3, CSS Transitions L2 §3) ──
// The Rust schedulers paint CSS animations and transitions; this is the script-visible model of
// them. Every CSS animation/transition is a real `CSSAnimation`/`CSSTransition` (an `Animation`)
// whose effect carries the `@keyframes` of the animation, or the from/to pair of the transition,
// and whose timing comes from the element's computed `animation-*`/`transition-*` lists.
//
// The objects are created where the style change is first seen: `getComputedStyle()` reads (the
// BUG-1293 overlay), `getAnimations()`, and the schedulers' `animationstart`/`transitionrun`
// events, whichever comes first. They own a clock record (`_c`) the overlay reads its progress
// from, so a seek (`currentTime`, `startTime`), `pause()`, `play()`, `finish()` and `cancel()`
// move the value `getComputedStyle()` reports; the scheduler's painted frame is not driven by
// the script (a known gap: `docs/how-to-work/engine-gaps.md`).
//
// Clock record `_c`: `start` — the `_css_now()` instant the animation's time is
// zero at; `pausedAt` — the instant it was paused at (current time = `pausedAt - start`), or null;
// `pending` — 'play'|'pause' until the next frame; `pend0` — a play-pending animation that has
// not started yet (current time 0, start time unresolved). Pending never slides `start`: the
// painted animation began at its creation, and the reported values stay continuous with it.

var _css_an_by_key = {};   // `nid:pseudo` → CSSAnimation[] in animation-name order
// `nid:pseudo` → the style epoch in which `animation-name` last read as `none`
// with no CSSAnimation object alive. A property read asks `_css_an_update`
// every time; without this it paid a `_lumen_get_computed_style` crossing for
// `animation-name` on every property of every element. The style epoch changes
// whenever the cascade could have changed the list, so a hit is safe.
var _css_an_none = Object.create(null);
var _css_an_none_count = 0;
var _css_style_epoch_fn = (typeof _lumen_style_epoch === 'function') ? _lumen_style_epoch : null;
function _css_style_epoch() { return _css_style_epoch_fn ? _css_style_epoch_fn() : -1; }
var _css_tr_by_key = {};   // `nid:property` → the CSSTransition in flight
// `nid` → число его записей в `_css_tr_by_key` (включая pseudo-ключи — все
// начинаются с `nid:`). Без него `_css_tr_prune` сканировал ВСЮ карту
// `for…in` на каждый `getComputedStyle` — O(переходы) на вызов даже когда у
// элемента переходов нет.
var _css_tr_nids = {};
// «Style change event» counter: transitions started by one style flush share it and sort by
// property name; those of different flushes keep the order they were started in.
var _css_gen = 1;

function CSSAnimation() { throw new TypeError('Illegal constructor'); }
CSSAnimation.prototype = Object.create(Animation.prototype);
function CSSTransition() { throw new TypeError('Illegal constructor'); }
CSSTransition.prototype = Object.create(Animation.prototype);
[[CSSAnimation, 'CSSAnimation'], [CSSTransition, 'CSSTransition']].forEach(function(p) {
    Object.defineProperty(p[0].prototype, 'constructor', { value: p[0], writable: true, configurable: true });
    Object.defineProperty(p[0].prototype, Symbol.toStringTag, { value: p[1], configurable: true });
});
Object.defineProperty(CSSAnimation.prototype, 'animationName',
    { get: function() { return this._cname; }, enumerable: true, configurable: true });
Object.defineProperty(CSSTransition.prototype, 'transitionProperty',
    { get: function() { return this._cprop; }, enumerable: true, configurable: true });

// Reading or driving an animation flushes style first (Web Animations §6.4): a change of
// `animation-name`/`animation-play-state`/`transition-*` made since is applied before the
// answer, as if a style recalc had run.
function _css_refresh(a) {
    if (a._refreshing) return;
    a._refreshing = true;
    try {
        if (a._ctype === 'a') _css_an_update(a._nid, a._pseudo);
        else if (a._ctype === 't') _wa_motion_tr_sync({ __nid__: a._nid });
    } finally {
        a._refreshing = false;
    }
}

function _css_invalid_state(msg) { return new DOMException(msg, 'InvalidStateError'); }

// The instant every CSS animation clock reads: the time of the last frame while frames are
// coming (a timeline does not advance inside a frame, so `startTime = timeline.currentTime -
// 150000` seeks to exactly 150 s), the task clock otherwise. Both are `performance.now()` based,
// so a start time is the same number on either.
function _css_now() {
    var f = _wa_current_time, c = _wa_gap_tr_clock();
    return (f > 0 && c - f < 100) ? f : c;
}

// End of the effect on the animation's timeline: delay + active duration + end delay.
function _css_end(a) {
    var e = a._eff;
    if (!e) return 0;
    var t = e._timing, dur = +t.duration || 0, it = t.iterations == null ? 1 : +t.iterations;
    var active = (dur === 0 || it === 0) ? 0 : dur * it;
    return Math.max((+t.delay || 0) + active + (+t.endDelay || 0), 0);
}

function _css_ct(a) {
    return !a._cx && a._c.pend0 ? 0 : _css_ct_real(a);
}

// The current time by the clock, whether or not the first frame has come: what relevance and the
// overlay go by.
function _css_ct_real(a) {
    if (a._cx) return null;
    var c = a._c;
    if (c.pausedAt !== null) return c.pausedAt - c.start;
    // A playing animation that has reached its end holds there (Web Animations §4.4.14).
    var ct = _css_now() - c.start, end = _css_end(a);
    return ct > end ? end : ct;
}

function _css_state(a) {
    if (a._cx) { a._ph = 'idle'; return 'idle'; }
    var c = a._c, st;
    if (c.pausedAt !== null) st = 'paused';
    else if (c.pending === 'play') st = 'running';
    else st = _css_ct(a) >= _css_end(a) ? 'finished' : 'running';
    _css_sync_finished(a, st === 'finished');
    _css_js_events(a);
    return st;
}

// Web Animations §4.4.9 «animation effect phases»: where the effect's local time sits against its
// start delay and active duration.
function _css_phase(a) {
    var e = a._eff;
    if (a._cx) return 'idle';
    // A script that set the effect to `null` ended the animation (`_css_end` is 0), so the
    // effect sits in its after phase — that is what fires its `animationend`.
    if (!e) return 'after';
    // A created-but-never-played animation (pending, no first frame yet) has not entered its
    // active interval: a seek of it is the start, not a step inside it.
    if (a._c.pend0) return 'before';
    var ct = _css_ct(a), t = e._timing, delay = +t.delay || 0;
    if (ct === null) return 'idle';
    var dur = +t.duration || 0, it = t.iterations == null ? 1 : +t.iterations;
    var active = (dur === 0 || it === 0) ? 0 : dur * it;
    if (ct < delay) return 'before';
    return ct >= delay + active ? 'after' : 'active';
}

// A script that writes a clock takes the animation's events over: the shell's scheduler never
// sees the seek and would report the boundaries of its own clock, so `_lumen_deliver_*_events`
// drops the start/end of a `_jsev` object and this file fires them instead. The phase the write
// starts from is the one before it.
function _css_take_clock(a) {
    if (a._jsev) return;
    a._jsev = true;
    a._ph = _css_phase(a);
}

// A script that drives a CSS animation's clock moves the painted frame with it: `cancel()`
// hands the element back its settled style, `play()`/a seek give the animation back to the
// frame loop. The shell's `AnimationScheduler` paints `opacity`/`transform`/colours/`height`
// and writes them into the computed-style snapshot; only it can stop doing so
// (CSSANIM-MODEL-2 срез S4). Transitions are the `TransitionScheduler`'s own (S5).
function _css_motion_cmd(kind, a, arg) {
    if (typeof _lumen_css_motion_cmd !== 'function') return;
    // A transition only reaches the frame loop's `TransitionScheduler` when the scheduler made
    // the object (`_css_tr_from_event`): it paints `opacity`/`transform`/colours/`height` itself.
    // The overlay's own transitions are cancelled and seeked here in JS.
    if (a._ctype === 't') {
        if (!a._ev || !a._cprop) return;
        if (kind === 'cancel') _lumen_css_motion_cmd('tcancel', a._nid, a._cprop, 0);
        else if (kind === 'seek') _lumen_css_motion_cmd('tseek', a._nid, a._cprop, arg || 0);
        return;
    }
    if (a._ctype !== 'a' || !a._cname) return;
    _lumen_css_motion_cmd(kind, a._nid, a._cname, arg || 0);
}

// CSS Animations L2 §4.2: a move across a phase boundary into `active` owes an
// `animationstart`/`transitionstart`, a move out of it an `animationend`/`transitionend`; a move
// from `before` straight to `after` (or back) crosses no active interval and fires nothing.
function _css_js_events(a) {
    if (!a._jsev) return;
    var was = a._ph, now = _css_phase(a);
    a._ph = now;
    if (was === now || was === 'idle' || now === 'idle') return;
    if ((now === 'active') === (was === 'active')) return;
    _css_fire_boundary(a, now === 'active');
}

// Fires one phase boundary of a script-driven animation: `start` enters the active interval
// (`animationstart`/`transitionstart`), otherwise leaves it. `elapsedTime` as the shell's own
// events carry it (`AnimationScheduler`): 0 at the start, the whole active duration at the end.
function _css_fire_boundary(a, start) {
    var t = (a._eff && a._eff._timing) || {}, dur = +t.duration || 0;
    var it = t.iterations == null ? 1 : +t.iterations;
    var elapsed = start ? 0 : (dur === 0 || it === 0 ? 0 : dur * it) / 1000;
    var evt;
    if (a._ctype === 't') {
        evt = new TransitionEvent(start ? 'transitionstart' : 'transitionend', {
            bubbles: true, cancelable: !start, isTrusted: true,
            propertyName: a._cprop, elapsedTime: elapsed
        });
    } else {
        evt = new AnimationEvent(start ? 'animationstart' : 'animationend', {
            bubbles: true, cancelable: false, isTrusted: true,
            animationName: a._cname, elapsedTime: elapsed
        });
    }
    _css_queue_css_event(a._nid, evt);
}

// Queue one CSS animation/transition event as a task, for the reason and with the mechanism of
// `Animation.prototype._fire`: WPT's `EventWatcher` is armed after the write that triggers the
// event, so a synchronous dispatch reads as «Not expecting event».
function _css_queue_css_event(nid, evt) {
    var rec = { sent: false, run: function() {
        if (rec.sent) return;
        rec.sent = true;
        var at = _wa_pending_events.indexOf(rec);
        if (at >= 0) _wa_pending_events.splice(at, 1);
        evt.target = _lumen_make_element(nid);
        _lumen_dispatch(nid, evt);
    } };
    _wa_pending_events.push(rec);
    var deadline = _lumen_now_ms();
    _lumen_timers.push({
        id: _lumen_timer_seq++, fn: function() { rec.run(); },
        deadline: deadline, interval: null, nesting: 0,
    });
    _lumen_request_wakeup(deadline);
}

// Does a script drive the clocks of the animation this shell event names?
function _css_js_owns_events(nid, name, transition) {
    if (transition) {
        var t = _css_tr_by_key[nid + ':' + name];
        return !!(t && t._jsev);
    }
    var list = _css_an_by_key[nid + ':'];
    if (!list) return false;
    for (var i = 0; i < list.length; i++) {
        if (list[i]._cname === name && list[i]._jsev) return true;
    }
    return false;
}

// Web Animations §4.4.14 «update the finished state»: resolve `finished` and queue the `finish`
// event on arrival at the end, and replace the promise when a seek takes the animation back.
function _css_sync_finished(a, fin) {
    if (fin && !a._fin) {
        a._fin = true;
        a._finishRej = null;
        a._onFinish();
    } else if (!fin && a._fin) {
        a._fin = false;
        _css_fresh_finished(a);
    }
}

function _css_fresh_finished(a) {
    a._finished = new Promise(function(res, rej) { a._finishRes = res; a._finishRej = rej; });
    a._finished.catch(function() {});   // an AbortError nobody awaited is not an error
}

// An effect a `getAnimations()` call lists: current (not yet over) or still in effect (filling).
function _css_relevant(a) {
    if (a._cx || !a._eff) return false;
    if (_css_ct_real(a) < _css_end(a)) return true;
    var fill = a._eff._timing.fill;
    return fill === 'forwards' || fill === 'both';
}

// Ready promise: pending until the next frame (Web Animations §4.4.8 «pending play/pause task»).
function _css_pend(a, kind) {
    var c = a._c;
    c.pending = kind;
    if (!c.readyRes) {
        a._ready = new Promise(function(res, rej) { c.readyRes = res; c.readyRej = rej; });
        a._ready.catch(function() {});
    }
    if (!c.raf) c.raf = requestAnimationFrame(function() { c.raf = 0; _css_complete_pending(a); });
}

function _css_complete_pending(a) {
    var c = a._c;
    if (c.pending === null) return;
    c.pending = null;
    c.pend0 = false;
    var res = c.readyRes;
    c.readyRes = c.readyRej = null;
    if (res) res(a);
    // The first frame of a play-pending animation is where its effect enters the active
    // interval: a script that replaced the effect or took the clock owes its start event here
    // (before this, the phase only moved for animations a seek touched).
    _css_state(a);
}

// Arms a one-shot timer for the next phase boundary of an observed animation — the end of the
// delay while it waits, the end of the effect after that — so `finished` settles, `finish` fires
// and a script-driven animation gets its `animationstart` without the script polling. Not armed
// for the many animations nobody looked at.
function _css_arm(a) {
    if (a._armed || a._cx || a._c.pausedAt !== null || !a._eff) return;
    var ct = _css_ct(a), delay = +a._eff._timing.delay || 0;
    var target = ct < delay ? delay : _css_end(a);
    if (target === Infinity) return;
    var wait = Math.max(0, target - ct);
    a._armed = true;
    var deadline = _lumen_now_ms() + wait;
    _lumen_timers.push({
        id: _lumen_timer_seq++, interval: null, nesting: 0, deadline: deadline,
        fn: function() {
            a._armed = false;
            if (a._cx) return;
            _css_state(a);
            if (!a._fin) _css_arm(a);
        },
    });
    _lumen_request_wakeup(deadline);
}

function _css_observe(a) {
    if (!a._css) return;
    a._obs = true;
    _css_arm(a);
}

// Defines `name` on both CSS interfaces. Non-enumerable, like the members it overrides.
function _css_define(name, desc) {
    desc.configurable = true;
    Object.defineProperty(CSSAnimation.prototype, name, desc);
    Object.defineProperty(CSSTransition.prototype, name, desc);
}

_css_define('currentTime', {
    get: function() { _css_refresh(this); return _css_ct(this); },
    set: function(v) {
        _css_refresh(this);
        if (v === null || v === undefined) {
            if (this._cx) return;
            throw new TypeError("Failed to set the 'currentTime' property on 'Animation': currentTime may not be changed to an unresolved value");
        }
        v = +v;
        if (isNaN(v)) throw new TypeError("Failed to set the 'currentTime' property on 'Animation': The provided double value is non-finite.");
        _css_take_clock(this);
        var a = this, c = a._c, now = _css_now();
        _css_readd(a);
        if (a._cx) { _css_revive(a); c.pausedAt = now; }
        c.pend0 = false;
        c.start = (c.pausedAt !== null ? c.pausedAt : now) - v;
        // A seek ends a pending play or pause: the start time is settled by the new current time.
        if (c.pending) _css_complete_pending(a);
        _css_state(a);
        _css_tr_restore(a);
        _css_motion_cmd('seek', a, _css_ct(a));
        _css_arm(a);
    },
});

_css_define('startTime', {
    get: function() {
        _css_refresh(this);
        var c = this._c;
        if (this._cx || c.pausedAt !== null || c.pending === 'play') return null;
        return c.start;
    },
    set: function(v) {
        var a = this, c = a._c, now = _css_now();
        _css_refresh(a);
        var wasPaused = !a._cx && c.pausedAt !== null;
        if (v === null || v === undefined) {
            // An unresolved start time freezes the animation at its current time.
            if (!a._cx && c.pausedAt === null) { _css_take_clock(a); var ct = _css_ct_real(a); c.start = now - ct; c.pausedAt = now; }
            if (c.pending) _css_complete_pending(a);
            _css_note_ps(a, wasPaused);
            return;
        }
        v = +v;
        if (isNaN(v)) throw new TypeError("Failed to set the 'startTime' property on 'Animation': The provided double value is non-finite.");
        _css_take_clock(a);
        _css_readd(a);
        if (a._cx) _css_revive(a);
        c.pausedAt = null;
        c.pend0 = false;
        c.start = v;
        if (c.pending) _css_complete_pending(a);
        _css_note_ps(a, wasPaused);
        _css_state(a);
        _css_tr_restore(a);
        _css_motion_cmd('seek', a, _css_ct(a));
        _css_arm(a);
    },
});

_css_define('pending', { get: function() { _css_refresh(this); return this._c.pending !== null; } });
_css_define('playState', { get: function() { _css_refresh(this); return this._state; } });

// A script's own change between paused and running stands against later changes of
// `animation-play-state` (CSS Animations L2 §3.3: the property no longer drives it).
function _css_note_ps(a, wasPaused) {
    if (a._ctype === 'a' && (!a._cx && a._c.pausedAt !== null) !== wasPaused) a._psOverride = true;
}

// An API `cancel()` leaves the object in place, idle; `play()` (or a seek) brings it back.
function _css_revive(a) {
    a._cx = false;
    a._fin = false;
    a._c.pausedAt = null;
    if (_wa_animations.indexOf(a) < 0) _wa_animations.push(a);
    _css_motion_cmd('restore', a);
}

function _css_cancel(a) {
    if (a._cx) return;
    var c = a._c, abort = function() { return new DOMException('The animation was aborted', 'AbortError'); };
    a._cx = true;
    if (c.readyRej) c.readyRej(abort());
    c.readyRes = c.readyRej = null;
    c.pending = null;
    c.pend0 = false;
    c.pausedAt = null;
    if (c.raf) { cancelAnimationFrame(c.raf); c.raf = 0; }
    a._ready = Promise.resolve(a);
    if (a._finishRej) a._finishRej(abort());
    a._fin = false;
    _css_fresh_finished(a);
    _css_motion_cmd('cancel', a);
    a._fire('cancel', null);
}

// The object leaves its element for good (the style no longer names it).
function _css_drop(a) {
    a._free = true;
    _css_cancel(a);
    var i = _wa_animations.indexOf(a);
    if (i >= 0) _wa_animations.splice(i, 1);
}

// A finished transition left the list; a seek or `play()` puts it back.
function _css_readd(a) {
    if (_wa_animations.indexOf(a) < 0) _wa_animations.push(a);
}

function _css_play(a) {
    _css_refresh(a);
    _css_readd(a);
    var c = a._c, now = _css_now();
    var wasPaused = !a._cx && c.pausedAt !== null;
    if (a._pbRate < 0 && _css_end(a) === Infinity) {
        throw _css_invalid_state('Cannot play a reversed animation with an infinite effect end');
    }
    if (a._cx) {
        _css_revive(a);
        c.start = now;
        c.pend0 = true;
        _css_fresh_finished(a);
        _css_pend(a, 'play');
        _css_tr_restore(a);
        _css_motion_cmd('seek', a, 0);
        _css_arm(a);
        return;
    }
    var finished = _css_ct(a) >= _css_end(a);
    if (c.pausedAt !== null) {
        c.start = finished ? now : now - (c.pausedAt - c.start);
        c.pausedAt = null;
        _css_pend(a, 'play');
    } else if (finished) {
        c.start = now;
        _css_pend(a, 'play');
    }
    if (finished) _css_sync_finished(a, false);
    _css_note_ps(a, wasPaused);
    _css_tr_restore(a);
    _css_motion_cmd('seek', a, _css_ct(a));
    _css_arm(a);
}

function _css_pause(a) {
    var c = a._c, now = _css_now();
    if (a._cx) { _css_revive(a); c.start = now; c.pausedAt = now; _css_pend(a, 'pause'); return; }
    if (c.pausedAt !== null) return;
    var ct = _css_ct_real(a);
    c.start = now - ct;
    c.pausedAt = now;
    c.pend0 = false;
    _css_pend(a, 'pause');
}

// `pause()` called by a script.
function _css_script_pause(a) {
    _css_refresh(a);
    _css_pause(a);
    // Unlike `play()`, a `pause()` of an animation that is already paused still takes it out of
    // the hands of `animation-play-state`.
    if (a._ctype === 'a') a._psOverride = true;
}

function _css_resume(a) {
    var c = a._c;
    if (a._cx || c.pausedAt === null) return;
    c.start = _css_now() - (c.pausedAt - c.start);
    c.pausedAt = null;
    _css_pend(a, 'play');
    _css_arm(a);
}

_css_define('play', { value: function() { _css_play(this); }, writable: true });
_css_define('pause', { value: function() { _css_script_pause(this); }, writable: true });
_css_define('cancel', { value: function() { _css_refresh(this); _css_cancel(this); }, writable: true });
_css_define('finish', {
    value: function() {
        var a = this, c = a._c;
        _css_refresh(a);
        var end = _css_end(a);
        if (end === Infinity) throw _css_invalid_state('Cannot finish an animation with an infinite effect end');
        _css_take_clock(a);
        var was = a._ph;
        if (a._cx) _css_revive(a);
        c.start = _css_now() - end;
        c.pausedAt = null;
        c.pend0 = false;
        if (c.pending) _css_complete_pending(a);
        // A `finish()` from before the active interval jumps over all of it, and a script
        // that owns the clock owes both boundaries: the start it never got and the end it
        // lands on (WPT `CSSAnimation-effect` «replacing a finished animation's effect with
        // a longer one fires an animationstart»).
        a._ph = 'after';
        if (was === 'before') _css_fire_boundary(a, true);
        if (was === 'before' || was === 'active') _css_fire_boundary(a, false);
        _css_motion_cmd('seek', a, _css_ct(a));
        _css_state(a);
    },
    writable: true,
});

// Builds the CSS animation or transition object: `proto` picks the interface, `nid` the element,
// `pseudo` (or null) the pseudo-element of the effect target, `clock` the record of §above.
function _css_new(proto, nid, pseudo, clock) {
    var a = Object.create(proto);
    var eff = new KeyframeEffect(_lumen_make_element(nid), [], {});
    eff.pseudoElement = pseudo || null;
    Animation.call(a, eff, _wa_doc_timeline);
    a._css = true;
    a._nid = nid;
    a._pseudo = pseudo || null;
    a._eff = eff;
    a._cx = false;
    a._fin = false;
    a._obs = false;
    a._effRepl = false;
    a._armed = false;
    a._c = clock;
    Object.defineProperty(a, 'effect', {
        get: function() { _css_refresh(this); return this._eff; },
        set: function(v) {
            if (v === this._eff) return;
            _css_take_clock(this);
            this._eff = v || null;
            this._effRepl = true;
            _wa_eff_repl_seen = true;
            if (v) Object.defineProperty(v, '_animation', { value: this, writable: true, configurable: true });
            // The new effect has its own end: a timer armed for the old one is stale.
            this._armed = false;
            _css_state(this);
            _css_arm(this);
        },
        enumerable: true, configurable: true,
    });
    // `timeline` reflects `animation-timeline`: a CSS animation reading it flushes style first,
    // like every other CSS Animation member (`animation-timeline: none` is `null`).
    Object.defineProperty(a, 'timeline', {
        get: function() { _css_refresh(this); return this._tl; },
        set: function(v) { this._tl = v; },
        enumerable: true, configurable: true,
    });
    a._tl = _wa_doc_timeline;
    Object.defineProperty(a, '_state', {
        get: function() { return _css_state(this); },
        set: function() {},
        configurable: true,
    });
    Object.defineProperty(a, 'ready', {
        get: function() { _css_refresh(this); return this._ready; },
        set: function(v) { this._ready = v; },
        enumerable: true, configurable: true,
    });
    Object.defineProperty(a, 'finished', {
        get: function() { _css_refresh(this); return this._finished; },
        set: function(v) { this._finished = v; },
        enumerable: true, configurable: true,
    });
    _css_fresh_finished(a);
    _css_pend(a, 'play');
    _wa_animations.push(a);
    return a;
}

function _css_new_clock() {
    return { start: _css_now(), pausedAt: null, pending: null, pend0: true,
             readyRes: null, readyRej: null, raf: 0 };
}

// Computed value of an `animation-*`/`transition-*` property of the element or one of its
// pseudo-elements.
function _css_prop(nid, pseudo, name) {
    // The `::view-transition` tree: the View Transitions shim's UA sheet under the page's rules.
    if (pseudo && pseudo.indexOf('::view-transition') === 0) {
        var vt = typeof _lumen_vt_pseudo_style === 'function' ? _lumen_vt_pseudo_style(pseudo.slice(2), nid) : null;
        return vt && vt[name] || '';
    }
    if (pseudo) return _lumen_get_computed_style_pseudo(nid, pseudo.slice(2), name) || '';
    return _lumen_computed_property(nid, name);
}

function _css_an_lists(nid, pseudo) {
    var lists = {};
    ['name', 'duration', 'delay', 'timing-function', 'iteration-count', 'direction', 'fill-mode',
     'play-state', 'composition', 'timeline'].forEach(function(p) {
        lists[p] = _wa_gap_tr_split(_css_prop(nid, pseudo, 'animation-' + p));
    });
    return lists;
}

// `@keyframes name` as Web Animations keyframes: one per `@keyframes` block, `animation-
// timing-function` / `animation-composition` of the block turned into its easing / composite.
function _css_an_keyframes(name, easing) {
    var json = _wa_gap_keyframes_json(name);
    if (json == null) return [];
    var frames = JSON.parse(json), out = [];
    for (var i = 0; i < frames.length; i++) {
        var kf = { offset: frames[i].offset, computedOffset: frames[i].offset, easing: easing, composite: 'auto' };
        var decls = frames[i].decls;
        for (var j = 0; j < decls.length; j++) {
            var prop = decls[j][0];
            if (prop === 'animation-timing-function') kf.easing = decls[j][1];
            else if (prop === 'animation-composition') kf.composite = decls[j][1];
            else kf[prop.replace(/-([a-z])/g, function(m, ch) { return ch.toUpperCase(); })] = decls[j][1];
        }
        out.push(kf);
    }
    out.sort(function(x, y) { return x.offset - y.offset; });
    return out;
}

// Copies the computed `animation-*` of list slot `i` onto the animation: the timing (unless a
// script replaced the effect) when it changed since the last copy, and a changed
// `animation-play-state` as a pause or a resume — a script's own `pause()`/`play()` stands until
// the style says something new.
function _css_an_apply(a, lists, i) {
    var pick = function(p) { var l = lists[p]; return l && l.length ? l[i % l.length] : ''; };
    var sig = [pick('duration'), pick('delay'), pick('iteration-count'), pick('direction'),
               pick('fill-mode')].join('|');
    if (a._sig !== sig && !a._effRepl && a._eff) {
        a._sig = sig;
        var itok = pick('iteration-count'), t = a._eff._timing;
        t.duration = _wa_gap_tr_seconds(pick('duration')) * 1000;
        t.delay = _wa_gap_tr_seconds(pick('delay')) * 1000;
        t.endDelay = 0;
        t.iterations = itok === 'infinite' ? Infinity : (parseFloat(itok) >= 0 ? parseFloat(itok) : 1);
        t.direction = pick('direction') || 'normal';
        t.fill = pick('fill-mode') || 'none';
        t.easing = 'linear';
        if (a._obs) _css_arm(a);
    }
    var ps = pick('play-state');
    if (a._cps !== ps) {
        var first = a._cps === undefined;
        a._cps = ps;
        if (!a._cx && (first || !a._psOverride)) {
            if (ps === 'paused') _css_pause(a);
            else if (!first) _css_resume(a);
        }
    }
    var comp = pick('composition');
    if (a._eff && !a._effRepl) a._eff.composite = comp === 'add' || comp === 'accumulate' ? comp : 'replace';
    // `animation-timeline` maps to the Animation, not the effect, so — like the play state — a
    // script's replacement of the effect does not freeze it. Only the two values a CSSAnimation
    // can carry as a JS object are mapped: `none` detaches it (`timeline` is `null`), `auto`
    // is the document timeline.
    var tl = pick('timeline') || 'auto';
    if (tl !== a._ctl) {
        a._ctl = tl;
        if (tl === 'none') a._tl = null;
        else if (tl === 'auto') a._tl = _wa_doc_timeline;
    }
}

function _css_vt_pseudo(pseudo) { return pseudo.indexOf('::view-transition') === 0; }

// A `::view-transition` pseudo-element whose own box, or an ancestor's in the tree, is
// `display: none` has no box, so no animation runs on it (CSS Animations L1 §3).
function _css_vt_hidden(nid, pseudo) {
    if (!pseudo) return false;
    var m = /^::view-transition(?:-(group|image-pair|old|new))?(?:\(([^()]+)\))?$/.exec(pseudo);
    if (!m) return false;
    var chain = [pseudo];
    if (m[1]) {
        var arg = '(' + m[2] + ')';
        if (m[1] === 'old' || m[1] === 'new') chain.push('::view-transition-image-pair' + arg);
        if (m[1] !== 'group') chain.push('::view-transition-group' + arg);
        chain.push('::view-transition');
    }
    for (var i = 0; i < chain.length; i++) {
        if (_css_prop(nid, chain[i], 'display') === 'none') return true;
    }
    return false;
}

function _css_boxless(nid) {
    return _lumen_get_computed_style(nid, 'computed:-lumen-boxless') !== ''
        || _lumen_get_computed_style(nid, 'display') === 'none';
}

// Re-reads the element's (or pseudo-element's) `animation-name` list and brings its CSSAnimation
// objects in line: new names create one, dropped names cancel theirs, repeated names keep one
// object per occurrence. Returns `[{anim, i}]` in list order (`i` = slot in the computed lists).
//
// Not re-entrant: dropping an animation fires its `cancel`, and the playback event reads
// `timeline` — a style flush. That nested update would still see the old list in
// `_css_an_by_key` and mint a second object for one name (CSSANIM-MODEL-2-S2).
var _css_an_updating = false;
function _css_an_update(nid, pseudo) {
    if (_css_an_updating) return [];
    var key = nid + ':' + (pseudo || '');
    // Fast negative: no live animation and `animation-name: none` in this style
    // epoch. A style change bumps the epoch and falls through to a re-read.
    var epoch = -1;
    if (_css_style_epoch_fn && _css_an_by_key[key] === undefined) {
        epoch = _css_style_epoch();
        if (_css_an_none[key] === epoch) return [];
    }
    _css_an_updating = true;
    try {
        return _css_an_update_now(nid, pseudo, key, epoch);
    } finally {
        _css_an_updating = false;
    }
}

function _css_an_update_now(nid, pseudo, key, epoch) {
    var cur = _css_an_by_key[key];
    var names = _wa_gap_tr_split(_css_prop(nid, pseudo, 'animation-name'));
    var none = names.length === 1 && (names[0] === 'none' || names[0] === '');
    var res = [];
    if (none && !cur) {
        if (_css_style_epoch_fn) {
            if (++_css_an_none_count > 50000) { _css_an_none = Object.create(null); _css_an_none_count = 1; }
            _css_an_none[key] = epoch >= 0 ? epoch : _css_style_epoch();
        }
        res.lists = null;
        return res;
    }
    delete _css_an_none[key];
    // CSS Animations L1 §3: an element that is not rendered runs no animation.
    if (none || (!pseudo || _css_vt_pseudo(pseudo) ? _css_boxless(nid) || _css_vt_hidden(nid, pseudo) : false)) names = [];
    var lists = _css_an_lists(nid, pseudo), next = [], occ = {};
    cur = cur || [];
    for (var i = 0; i < names.length; i++) {
        var name = names[i];
        if (name === 'none' || name === '') continue;
        var k = occ[name] = (occ[name] === undefined ? 0 : occ[name] + 1), anim = null;
        for (var j = 0; j < cur.length; j++) {
            if (cur[j]._cname === name && cur[j]._occ === k) { anim = cur[j]; break; }
        }
        if (!anim) {
            if (!_wa_motion_has_frames(name)) continue;
            anim = _css_new(CSSAnimation.prototype, nid, pseudo, _css_new_clock());
            anim._ctype = 'a';
            anim._cname = name;
            anim._occ = k;
            anim._eff._keyframes = _css_an_keyframes(name, (lists['timing-function'][i % lists['timing-function'].length]) || 'ease');
        }
        _css_an_apply(anim, lists, i);
        anim._cord = i;
        next.push(anim);
        res.push({ anim: anim, i: i });
    }
    for (var d = 0; d < cur.length; d++) {
        if (next.indexOf(cur[d]) < 0) _css_drop(cur[d]);
    }
    if (next.length) _css_an_by_key[key] = next; else delete _css_an_by_key[key];
    res.lists = lists;
    return res;
}

// A transition the overlay (or a `transitionrun` event) just started; `run` is its clock record
// and what the overlay reads its progress from. `pseudo` — the pseudo-element the transition
// runs on, `null` for the element itself.
function _css_tr_start(nid, pseudo, kebab, camel, run) {
    run.pausedAt = null;
    run.pending = null;
    run.pend0 = true;
    run.readyRes = run.readyRej = null;
    run.raf = 0;
    var a = _css_new(CSSTransition.prototype, nid, pseudo, run);
    run._anim = a;
    a._ctype = 't';
    a._cprop = kebab;
    a._cgen = _css_gen;
    var easing = run.easing || 'ease';
    a._eff._timing = {
        duration: run.dur, delay: run.delay, endDelay: 0, fill: 'backwards',
        iterationStart: 0, iterations: 1, easing: easing, direction: 'normal'
    };
    var k0 = { offset: 0, computedOffset: 0, easing: 'linear', composite: 'auto' };
    var k1 = { offset: 1, computedOffset: 1, easing: 'linear', composite: 'auto' };
    k0[camel] = run.from;
    k1[camel] = run.to;
    a._eff._keyframes = [k0, k1];
    var trKey = _wa_tr_key(nid, pseudo, kebab);
    if (!_css_tr_by_key[trKey]) _css_tr_nids[nid] = (_css_tr_nids[nid] || 0) + 1;
    _css_tr_by_key[trKey] = a;
    return a;
}

// The transition of `run` is cancelled by a style change — unless it already finished.
function _css_tr_cancel(run) {
    var a = run && run._anim;
    if (a && !a._cx && _css_ct_real(a) < _css_end(a)) _css_drop(a);
}

// A finished transition that a script plays again or seeks back into is a transition in flight
// once more: its record goes back under the overlay (unless the style has moved on since).
function _css_tr_restore(a) {
    if (a._ctype !== 't' || a._cx) return;
    var key = _wa_tr_key(a._nid, a._pseudo, a._cprop), rec = _wa_gap_tr[key], run = a._c;
    if (!rec || rec.run || rec.finishedRun !== run) return;
    if (_css_ct_real(a) >= _css_end(a)) return;
    run.done = false;
    rec.run = run;
    rec.finishedRun = null;
    if (!_css_tr_by_key[key]) _css_tr_nids[a._nid] = (_css_tr_nids[a._nid] || 0) + 1;
    _css_tr_by_key[key] = a;
}

// The transition is over (finished or cancelled): it leaves the element's list. The object
// stays usable — a seek or `play()` puts it back.
function _css_tr_retire(nid, pseudo, kebab) {
    var key = _wa_tr_key(nid, pseudo, kebab), a = _css_tr_by_key[key];
    if (!a) return;
    delete _css_tr_by_key[key];
    if (--_css_tr_nids[nid] <= 0) delete _css_tr_nids[nid];
    var i = _wa_animations.indexOf(a);
    if (i >= 0) _wa_animations.splice(i, 1);
}

// `transitionrun` from the Rust scheduler (opacity, transform, colours, height): the overlay
// does not run those, so the object is made here, from the computed `transition-*` lists.
function _css_tr_from_event(nid, prop) {
    var key = nid + ':' + prop, a = _css_tr_by_key[key];
    if (a && !a._cx && _css_relevant(a)) return a;
    var tm = _wa_gap_tr_timing(nid, null, prop);
    var run = { from: '', to: '', start: _css_now(), dur: tm ? tm.dur * 1000 : 0,
                delay: tm ? tm.delay * 1000 : 0, easing: tm ? tm.easing : 'ease', done: false };
    a = _css_tr_start(nid, null, prop, prop.replace(/-([a-z])/g, function(m, c) { return c.toUpperCase(); }), run);
    a._ev = true;
    return a;
}

// `transitioncancel` from the Rust scheduler: only a transition made from its `transitionrun`
// is cancelled by it — the overlay cancels its own when it sees the style change.
function _css_tr_event_cancel(nid, prop) {
    var key = nid + ':' + prop, a = _css_tr_by_key[key];
    if (!a || !a._ev) return;
    delete _css_tr_by_key[key];
    if (--_css_tr_nids[nid] <= 0) delete _css_tr_nids[nid];
    _css_drop(a);
}

// `getComputedStyle(el)` is a style recalc: a running transition of the element whose
// `transition-property` (or the value itself) changed is cancelled there, whichever property
// is read next.
var _css_tr_pruning = false;
function _css_tr_prune(nid) {
    if (_css_tr_pruning) return;
    if (!_css_tr_nids[nid]) return;
    _css_tr_pruning = true;
    try { _wa_motion_tr_sync({ __nid__: nid }); } finally { _css_tr_pruning = false; }
}

// Every element with CSS animations, for `document.getAnimations()`.
// Style-epoch gate for `_css_an_update_all`: the whole-document scan below is
// ~1 computed-style read per element (plus ~9 more on elements that name an
// animation), and its answer can only change when a flush publishes a new style
// snapshot — `animation-*`, `display`, the `@keyframes` registry and the DOM all
// derive from it. A page polling `document.getAnimations()` between mutations
// would otherwise pay the full scan on every call. The pending flush is forced
// first (one `display` read on the root) so the epoch compared is the fresh one.
var _css_an_all_epoch = -1;
function _css_an_update_all() {
    var rootNid = document.documentElement && document.documentElement.__nid__;
    if (rootNid != null && typeof _lumen_get_computed_style === 'function') {
        _lumen_get_computed_style(rootNid, 'display');
    }
    var epoch = typeof _lumen_style_epoch === 'function' ? _lumen_style_epoch() : 0;
    if (epoch !== 0 && _css_an_all_epoch === epoch) return;
    _css_an_all_epoch = epoch;
    for (var key in _css_an_by_key) {
        var at = key.indexOf(':');
        _css_an_update(+key.slice(0, at), key.slice(at + 1) || null);
    }
    // The view-transition tree has UA `@keyframes` of its own, whatever the sheets define.
    var vtOwners = typeof _lumen_vt_pseudo_owners === 'function' ? _lumen_vt_pseudo_owners() : [];
    var rootEl = document.documentElement;
    if (rootEl && rootEl.__nid__ != null && vtOwners.indexOf(rootEl.__nid__) < 0) vtOwners.push(rootEl.__nid__);
    // (owners of a finished transition too: their pseudo-element animations are dropped here)
    for (var seenNid in _wa_vt_seen) if (vtOwners.indexOf(+seenNid) < 0) vtOwners.push(+seenNid);
    for (var o = 0; o < vtOwners.length; o++) {
        var vtp = _wa_pseudo_targets({ __nid__: vtOwners[o] }).filter(_css_vt_pseudo);
        for (var v = 0; v < vtp.length; v++) _css_an_update(vtOwners[o], vtp[v]);
    }
    if (typeof _lumen_has_keyframes === 'function' && !_lumen_has_keyframes()) return;
    // PERF-ANIM-CANDIDATES: the flush publishes the (node, pseudo) pairs whose
    // computed style names a CSS animation — walking it replaces the
    // `querySelectorAll('*')` scan plus a computed-style read per element per
    // pseudo-element (~4 native reads × every element). Native missing or an
    // unparsable answer (worker/test harness) falls back to the full scan.
    if (typeof _lumen_animation_candidates === 'function') {
        var cands = null;
        try { cands = JSON.parse(_lumen_animation_candidates()); } catch (e) { cands = null; }
        if (cands !== null) {
            for (var n = 0; n < cands.length; n++) _css_an_update(cands[n][0], cands[n][1]);
            return;
        }
    }
    var els = document.querySelectorAll('*');
    for (var n = 0; n < els.length; n++) {
        var nid = els[n].__nid__;
        if (nid == null) continue;
        _css_an_update(nid, null);
        var ps = _wa_pseudo_targets(els[n]);
        for (var q = 0; q < ps.length; q++) _css_an_update(nid, ps[q]);
    }
}

// The element's `getAnimations()` entry point: brings the CSS animations of the element and its
// pseudo-elements up to date.
function _wa_gap_an_sync(target, pseudo) {
    var nid = target && target.__nid__;
    if (nid == null) return;
    _css_an_update(nid, pseudo || null);
}

// `getComputedStyle()` is a style recalc: an element whose `animation-name` dropped a running
// animation has it cancelled there, whichever property is read next.
function _wa_motion_prune(nid) {
    if (_css_an_by_key[nid + ':']) _css_an_update(nid, null);
}

// ── Web Locks API (W3C Web Locks API §5) ──────────────────────────────────────
// navigator.locks.request(name[, options], callback) → Promise
// navigator.locks.query() → Promise<{held, pending}>
//
// Single-context implementation: locks are scoped to one JS context (page).
// Cross-context coordination (cross-tab mutex) is Phase 3 / multi-process.
//
// Lock modes:
//   'exclusive' (default): one holder max; blocked by any existing lock.
//   'shared': concurrent readers allowed; blocked only by exclusive holders.
//
// Options (all optional):
//   mode       'exclusive' | 'shared'  (default 'exclusive')
//   signal     AbortSignal             (cancel queued request on abort)
//   ifAvailable boolean                (callback(null) if not immediately free)
//   steal      boolean                 (evict current holders; grant immediately)
(function() {
  var _locks = {};  // name → { excl, shared, queue[] }

  function _st(name) {
    if (!_locks[name]) _locks[name] = { excl: 0, shared: 0, queue: [] };
    return _locks[name];
  }

  function _canAcq(st, mode) {
    return mode === 'exclusive' ? st.excl === 0 && st.shared === 0 : st.excl === 0;
  }

  function _acq(st, mode) {
    if (mode === 'exclusive') st.excl++; else st.shared++;
  }

  function _rel(st, mode) {
    if (mode === 'exclusive') { if (st.excl   > 0) st.excl--;   }
    else                      { if (st.shared > 0) st.shared--; }
    _drain(st);
  }

  function _drain(st) {
    var i = 0;
    while (i < st.queue.length) {
      var req = st.queue[i];
      if (!_canAcq(st, req.mode)) break;
      _acq(st, req.mode);
      st.queue.splice(i, 1);
      req.grant();
      if (req.mode === 'exclusive') break; // exclusive acquired — stop draining
      // shared acquired — continue to try more queued shared requests
    }
  }

  function _run(cb, lock, resolve, reject, st, mode) {
    var res;
    try { res = cb(lock); } catch (e) { _rel(st, mode); reject(e); return; }
    Promise.resolve(res).then(
      function(v) { _rel(st, mode); resolve(v); },
      function(e) { _rel(st, mode); reject(e); }
    );
  }

  function Lock(name, mode) {
    Object.defineProperty(this, 'name', { value: name, enumerable: true });
    Object.defineProperty(this, 'mode', { value: mode, enumerable: true });
  }

  function LockManager() {}

  LockManager.prototype.request = function(name, a, b) {
    var opts = {}, cb;
    if (typeof a === 'function') { cb = a; }
    else { opts = a && typeof a === 'object' ? a : {}; cb = b; }

    if (typeof cb !== 'function')
      return Promise.reject(new TypeError('LockManager.request: callback required'));
    if (name == null)
      return Promise.reject(new TypeError('LockManager.request: name required'));

    name = String(name);
    var mode = opts.mode != null ? String(opts.mode) : 'exclusive';
    if (mode !== 'exclusive' && mode !== 'shared')
      return Promise.reject(
        new TypeError('LockManager.request: mode must be exclusive or shared'));

    var sig    = opts.signal     || null;
    var ifAvl  = !!opts.ifAvailable;
    var steal  = !!opts.steal;
    var st     = _st(name);

    if (steal) {
      // Evict all current holders and remove exclusive pending requests.
      st.excl = 0; st.shared = 0;
      for (var qi = st.queue.length - 1; qi >= 0; qi--) {
        if (st.queue[qi].mode === 'exclusive') {
          st.queue[qi].abort(new DOMException('Lock stolen', 'AbortError'));
          st.queue.splice(qi, 1);
        }
      }
    }

    return new Promise(function(resolve, reject) {
      if (sig && sig.aborted) {
        reject(sig.reason instanceof Error ? sig.reason
          : new DOMException('The operation was aborted.', 'AbortError'));
        return;
      }
      if (_canAcq(st, mode)) {
        _acq(st, mode);
        _run(cb, new Lock(name, mode), resolve, reject, st, mode);
        return;
      }
      if (ifAvl) {
        var r2;
        try { r2 = cb(null); } catch (e2) { reject(e2); return; }
        Promise.resolve(r2).then(resolve, reject);
        return;
      }
      // Queue the request.
      var granted = false, abortH = null;
      function onGrant() {
        if (granted) return; granted = true;
        if (sig && abortH) sig.removeEventListener('abort', abortH);
        _run(cb, new Lock(name, mode), resolve, reject, st, mode);
      }
      function onAbort() {
        if (granted) return;
        for (var j = 0; j < st.queue.length; j++) {
          if (st.queue[j].grant === onGrant) { st.queue.splice(j, 1); break; }
        }
        var reason = (sig && sig.reason instanceof Error)
          ? sig.reason : new DOMException('The operation was aborted.', 'AbortError');
        reject(reason);
      }
      if (sig) { abortH = onAbort; sig.addEventListener('abort', abortH); }
      st.queue.push({ mode: mode, grant: onGrant, abort: onAbort });
    });
  };

  LockManager.prototype.query = function() {
    var held = [], pending = [];
    for (var n in _locks) {
      var s = _locks[n];
      for (var i = 0; i < s.excl;   i++) held.push({ name: n, mode: 'exclusive', clientId: '' });
      for (var j = 0; j < s.shared; j++) held.push({ name: n, mode: 'shared',    clientId: '' });
      for (var k = 0; k < s.queue.length; k++)
        pending.push({ name: n, mode: s.queue[k].mode, clientId: '' });
    }
    return Promise.resolve({ held: held, pending: pending });
  };

  var _lockMgr = new LockManager();
  Object.defineProperty(navigator, 'locks', {
    value: _lockMgr, configurable: true, writable: false, enumerable: true,
  });
  window.LockManager = LockManager;
  window.Lock = Lock;
})();

// ── Screen Wake Lock API (W3C Screen Wake Lock §6.5) ──────────────────────────
// navigator.wakeLock.request('screen') → Promise<WakeLockSentinel>
// Phase 1 stub: always resolves (no OS integration yet; release is a no-op).
(function() {
  function WakeLockSentinel(type) {
    Object.defineProperty(this, 'type', { value: type, enumerable: true });
    this.released  = false;
    this._listeners = [];
  }
  WakeLockSentinel.prototype.release = function() {
    if (this.released) return Promise.resolve();
    this.released = true;
    var ev = { type: 'release', target: this };
    if (typeof this._onrelease === 'function') try { this._onrelease(ev); } catch(e) { _lumen_report_exception(e); }
    for (var i = 0; i < this._listeners.length; i++) try { this._listeners[i](ev); } catch(e) { _lumen_report_exception(e); }
    return Promise.resolve();
  };
  Object.defineProperty(WakeLockSentinel.prototype, 'onrelease', {
    get: function() { return this._onrelease || null; },
    set: function(fn) { this._onrelease = typeof fn === 'function' ? fn : null; },
    configurable: true,
  });
  WakeLockSentinel.prototype.addEventListener = function(t, fn) {
    if (t === 'release' && typeof fn === 'function') this._listeners.push(fn);
  };
  WakeLockSentinel.prototype.removeEventListener = function(t, fn) {
    var i = this._listeners.indexOf(fn); if (i >= 0) this._listeners.splice(i, 1);
  };

  // BUG-765: `wake_lock.rs`'s `install_wake_lock_bindings_v8` (Ph1, real OS
  // integration) runs later in `install_dom` and redefines `navigator.wakeLock`
  // unconditionally over this Phase-0 stub — except when it is gated off on an
  // insecure origin, in which case this assignment must not leave the stub
  // behind as a substitute (`[SecureContext]`, Screen Wake Lock §4). Gated the
  // same way as that later module.
  if (_lumen_secure_context !== false) {
      navigator.wakeLock = {
        request: function(type) {
          if (type !== 'screen')
            return Promise.reject(
              new DOMException('Unsupported wake lock type: ' + String(type), 'NotSupportedError'));
          return Promise.resolve(new WakeLockSentinel(String(type)));
        },
      };
  }
  window.WakeLockSentinel = WakeLockSentinel;
})();

// ── Network Information API (W3C Network Information §7) ──────────────────────
// navigator.connection — effective type, downlink, downlinkMax, rtt, saveData.
// Phase 1 stub: reports '4g'/10 Mbps/100 ms (reasonable desktop default).
(function() {
  // §7 declares `interface NetworkInformation : EventTarget` with no
  // constructor, so this is a real interface chained to the shared
  // EventTarget (BUG-664) — not a flat object with no-op listener stubs, which
  // silently dropped every `change` subscription and failed `instanceof
  // EventTarget`. The attributes are getter-only accessors on the prototype
  // (readonly WebIDL attributes, class of BUG-366) over closure state, so page
  // script cannot answer for the engine by plain assignment.
  function NetworkInformation() { throw new TypeError('Illegal constructor'); }
  NetworkInformation.prototype = Object.create(EventTarget.prototype);
  NetworkInformation.prototype.constructor = NetworkInformation;
  Object.defineProperty(NetworkInformation.prototype, Symbol.toStringTag,
    { value: 'NetworkInformation', configurable: true });

  var state = {
    // `type` намеренно отсутствует: Chrome desktop его не экспонирует
    // (BUG-1835 — Ozон abt сравнивает форму объекта с эталоном).
    effectiveType: '4g',
    // Измеренной пропускной способности у нас нет — правдоподобная
    // оценка для проводного broadband (Chrome округляет до сотых).
    downlink:      4.35,
    // BUG-641: WICG Network Information §`downlinkMax` — with no knowledge of
    // the underlying link's max speed the UA reports +Infinity.
    downlinkMax:   Infinity,
    rtt:           100,
    saveData:      false,
  };
  Object.keys(state).forEach(function(name) {
    Object.defineProperty(NetworkInformation.prototype, name, {
      get: function() { return state[name]; },
      enumerable: true, configurable: true,
    });
  });
  // `attribute EventHandler onchange` — EventTarget.dispatchEvent invokes it
  // after the listeners. Nothing dispatches `change` yet: Lumen has no live
  // network measurement, the values above are static.
  var onchange = null;
  Object.defineProperty(NetworkInformation.prototype, 'onchange', {
    get: function() { return onchange; },
    set: function(fn) { onchange = typeof fn === 'function' ? fn : null; },
    enumerable: true, configurable: true,
  });

  var connection = Object.create(NetworkInformation.prototype);
  EventTarget.call(connection);
  navigator.connection = connection;
  window.NetworkInformation = NetworkInformation;
})();

// ── navigator.userActivation (HTML LS §6.4) ───────────────────────────────────
// GAP-USERACT (BUG-751): backed by the engine's own transient-activation
// clock. `_lumen_mark_user_activation` is called from the shell-driven
// trusted-input dispatch helpers below (never from a page's own
// dispatchEvent()), and `isActive`/`hasBeenActive` read the live state
// through natives registered by `install_user_activation`
// (v8_runtime/install/platform.rs) — not a static snapshot.
// Chrome: `UserActivation` は interface で、isActive/hasBeenActive は
// prototype のenumerable getter。インスタンスに enumerable getter を
// くと JSON.stringify が {"isActive":...} をし、Chrome の {} という。
function UserActivation() { throw new TypeError('Illegal constructor'); }
Object.defineProperty(UserActivation.prototype, Symbol.toStringTag, { value: 'UserActivation', configurable: true });
Object.defineProperty(UserActivation.prototype, 'isActive', {
  get: function() { return _lumen_user_activation_is_active(); },
  enumerable: true, configurable: true,
});
Object.defineProperty(UserActivation.prototype, 'hasBeenActive', {
  get: function() { return _lumen_user_activation_has_been_active(); },
  enumerable: true, configurable: true,
});
Object.defineProperty(globalThis, 'UserActivation', { value: UserActivation, writable: true, enumerable: false, configurable: true });
Object.defineProperty(navigator, 'userActivation', {
  value: Object.create(UserActivation.prototype),
  configurable: true, writable: false, enumerable: true,
});

// ── Web Share API (W3C Web Share §4) ──────────────────────────────────────────
// Phase 1 stub: always rejects (no OS share-sheet integration yet).
navigator.share = function(_data) {
  return Promise.reject(
    new DOMException('navigator.share is not supported in Lumen Phase 1.', 'NotSupportedError'));
};
navigator.canShare = function() { return false; };

// ── window.reportError() (HTML LS §8.1.3.6) ───────────────────────────────────
// Fires an ErrorEvent on window for the given error (uncaught-error pipeline).
function reportError(err) {
  var msg = err instanceof Error ? err.message : String(err);
  var ev = new ErrorEvent('error', { error: err, message: msg, bubbles: true, cancelable: true });
  window.dispatchEvent(ev);
}
window.reportError = reportError;

// ── DOM GC collect (idle shell tick) ─────────────────────────────────────────
// Called by the shell's GcTick every 30 s with an array of node IDs that
// have been detached from the document and have zero live JS references —
// `Document::js_ref_count` is now a real count (GAP-P3GCJSDOM,
// `_lumen_wrapper_cache_set`/`_lumen_node_wrapper_finalizer` above), so a
// node only shows up here once V8 has actually collected every wrapper it
// ever built for it; a live JS variable pointing at a detached node keeps
// it out of this list indefinitely. Purges JS-side per-node caches so dead
// nodes don't retain memory through maps:
//   - _lumen_listeners        keyed by 'nid:eventtype'
//   - _lumen_capture_listeners same key shape, capture-phase half (BUG-873)
//   - _lumen_on_handlers      keyed by 'nid:type' (BUG-360 on<type> IDL attributes)
//   - _lumen_img_state        keyed by nid (BUG-630 decoded-image state)
//   - _input_values           keyed by nid
//   - _lumen_element_wrappers keyed by nid (BUG-291 identity cache; the
//     `WeakRef` slot here is already stale by the time this runs — this
//     just drops the dict entry so the map itself doesn't grow forever)
// The arena itself is append-only in Phase 1; physical compaction is Phase 3.
function _lumen_gc_collect(nids) {
    for (var i = 0; i < nids.length; i++) {
        var nid = nids[i];
        var prefix = String(nid) + ':';
        var plen   = prefix.length;
        for (var key in _lumen_listeners) {
            if (key.length > plen && key.substring(0, plen) === prefix) {
                delete _lumen_listeners[key];
            }
        }
        // BUG-873 added a second store with the same key shape; a dead node must
        // not keep its capture listeners alive after losing its bubble ones.
        for (var ckey in _lumen_capture_listeners) {
            if (ckey.length > plen && ckey.substring(0, plen) === prefix) {
                delete _lumen_capture_listeners[ckey];
            }
        }
        for (var okey in _lumen_on_handlers) {
            if (okey.length > plen && okey.substring(0, plen) === prefix) {
                delete _lumen_on_handlers[okey];
            }
        }
        delete _input_values[nid];
        delete _lumen_img_state[nid];
        // BUG-441: the control's runtime value lives document-side; a dead node
        // must not keep its slot in that map either.
        _lumen_clear_dirty_value(nid);
        // BUG-444: same for the control's runtime checkedness.
        _lumen_clear_dirty_checked(nid);
        delete _canvas2d_ctxs[nid];
        delete _lumen_element_wrappers[nid];
        // BUG-383 per-nid form state.
        delete _lumen_option_selected[nid];
        _lumen_clear_text_selection(nid);
        _lumen_set_indeterminate(nid, false);
        delete _lumen_click_in_progress[nid];
    }
}

// B-7: CSS Resize property Phase 1 — apply element width/height changes from grip drag.
// Called during CursorMoved when resize_active is set.
// start_x/y are saved at MouseInput Pressed; delta is computed from current cursor position.
// The binding updates element's inline style: width = computed_width + delta_x; height = computed_height + delta_y.
function _lumen_apply_resize(nid, delta_x, delta_y) {
    var elem = _lumen_make_element(nid);
    if (!elem) return;

    var style = elem.style;
    if (!style) return;

    // Get current computed dimensions (bounding rect: [x, y, w, h])
    var rect = _lumen_get_bounding_rect(nid);
    if (!rect) return;

    var curr_width = rect[2];
    var curr_height = rect[3];

    // Apply delta to compute new width/height
    var new_width = Math.max(0, curr_width + delta_x);
    var new_height = Math.max(0, curr_height + delta_y);

    // Update inline style (will trigger relayout + repaint)
    style.width = new_width + 'px';
    style.height = new_height + 'px';
}

// D-6: Extension system stub — chrome.runtime API Phase 0.
// Provides enough surface so existing extension content-scripts don't throw on import.
// Phase 0: sendMessage is fire-and-forget (message goes to native no-op binding).
// Phase 1: shell wires up a real message bus between content scripts and extension background.
// Guard: only install when _LUMEN_EXTENSION_ACTIVE is set (avoids CDP automation detection markers).
(function() {
    if (typeof globalThis === 'undefined' || !__lumen_C._LUMEN_EXTENSION_ACTIVE) { return; }
    var _rt = {
        id: 'lumen-extension',
        sendMessage: function(msg, callback) {
            _lumen_chrome_runtime_send_message(JSON.stringify(msg));
            if (typeof callback === 'function') { callback(undefined); }
        },
        onMessage: {
            _listeners: [],
            addListener: function(fn) { this._listeners.push(fn); },
            removeListener: function(fn) {
                this._listeners = this._listeners.filter(function(l) { return l !== fn; });
            },
            hasListener: function(fn) { return this._listeners.indexOf(fn) !== -1; }
        },
        getURL: function(path) { return 'chrome-extension://lumen-extension/' + path; },
        getManifest: function() { return { name: '', version: '0', manifest_version: 3 }; }
    };
    if (typeof globalThis !== 'undefined') {
        globalThis.chrome = globalThis.chrome || {};
        globalThis.chrome.runtime = _rt;
        globalThis.browser = { runtime: _rt };
    }
    if (typeof window !== 'undefined') {
        window.chrome = window.chrome || {};
        window.chrome.runtime = _rt;
        window.browser = { runtime: _rt };
    }
})();

// ── scroll events helpers ──────────────────────────────────────────────────────
// Called from Rust (QuickJsRuntime::fire_element_scroll / fire_window_scroll)
// after scroll position changes.  Per WHATWG HTML §8.1.6.2 scroll events are
// non-bubbling (bubbles:false) and non-cancelable.
function _lumen_fire_scroll_on_element(nid) {
    var el = _lumen_make_element(nid);
    if (!el) return;
    var ev = new Event('scroll', { bubbles: false, cancelable: false });
    el.dispatchEvent(ev);
}
function _lumen_fire_window_scroll_event() {
    var ev = new Event('scroll', { bubbles: false, cancelable: false });
    if (typeof window !== 'undefined') { window.dispatchEvent(ev); }
    if (typeof document !== 'undefined') { document.dispatchEvent(ev); }
    // GAP-VVPORT: no pinch-zoom/pan model, so the visual viewport's offset
    // never diverges from the layout viewport's — both fire from the same
    // page-scroll step (Visual Viewport spec §2.4 「scroll」steps).
    if (typeof window !== 'undefined' && window.visualViewport) {
        window.visualViewport.dispatchEvent(new Event('scroll', { bubbles: false, cancelable: false }));
    }
}
// BUG-822: the `scrollend` half of the same pair (CSSOM-View §14 «scrollend»).
// The shell calls these once a scrolling sequence has *completed*, which for an
// instant scroll is the very rendering update that also fired `scroll` — the
// spec explicitly allows both in one frame — and for a smooth animation or
// touch momentum is the update on which it stopped driving the position.
// Like `scroll`, `scrollend` is non-bubbling and non-cancelable.
function _lumen_fire_scrollend_on_element(nid) {
    // SMOOTH-SCROLL: a stepped animation pays one `scrollend` when it ends
    // (`_lumen_fire_scrollend_now`); the one each of its steps would bring is held back.
    if (!_lumen_scrollend_bypass && _lumen_smooth_anims[nid] !== undefined) return;
    var el = _lumen_make_element(nid);
    if (!el) return;
    var ev = new Event('scrollend', { bubbles: false, cancelable: false });
    el.dispatchEvent(ev);
}
function _lumen_fire_window_scrollend_event() {
    if (!_lumen_scrollend_bypass && _lumen_smooth_anims.p !== undefined) return;
    var ev = new Event('scrollend', { bubbles: false, cancelable: false });
    if (typeof window !== 'undefined') { window.dispatchEvent(ev); }
    if (typeof document !== 'undefined') { document.dispatchEvent(ev); }
}

// BUG-630 (GAP-LOADEV срез 1): the shell calls these once its own decode
// pipeline (eager or lazy) settles for the `<img>` at `nid` — this is the only
// place `_lumen_img_state` is written. Per HTML LS §4.8.4.3, a failed decode
// still flips `complete` to `true` (the load attempt is over, not still in
// flight) with `naturalWidth`/`naturalHeight` at their zero default. Both
// events are non-bubbling, non-cancelable, plain `Event` (§4.8.4.3/§8.1.5.3),
// same shape as `scroll`/`scrollend` above.
function _lumen_fire_image_load(nid, width, height) {
    _lumen_img_state[nid] = { complete: true, naturalWidth: width, naturalHeight: height };
    var el = _lumen_make_element(nid);
    if (!el) return;
    el.dispatchEvent(new Event('load', { bubbles: false, cancelable: false }));
}
function _lumen_fire_image_error(nid) {
    _lumen_img_state[nid] = { complete: true, naturalWidth: 0, naturalHeight: 0 };
    var el = _lumen_make_element(nid);
    if (!el) return;
    el.dispatchEvent(new Event('error', { bubbles: false, cancelable: false }));
}

// FRAME-1: fired on a sub-document's window when its viewport (the host
// `<iframe>`'s content box) actually changes size (`frames.rs::sync_frame_viewports`).
// Also the top-level path since GAP-VVPORT (`app/mod.rs::WindowEvent::Resized`).
// Per HTML LS §7.4.4 the resize event targets `window` only — unlike `scroll`,
// it has no legacy `document`-target form.
function _lumen_fire_window_resize_event() {
    var ev = new Event('resize', { bubbles: false, cancelable: false });
    if (typeof window !== 'undefined') { window.dispatchEvent(ev); }
    // GAP-VVPORT: a layout-viewport resize always changes the visual
    // viewport's size too (it stays `layout / meta_viewport_scale`), so the
    // Visual Viewport API's own `resize` (spec §2.4) fires from the same size
    // change as the layout-viewport `window` one. A resize caused only by
    // `<meta viewport initial-scale>` becoming known after the initial parse
    // (no window resize) does not fire this — a narrower gap than the pinch
    // /meta-scale model this GAP does not implement at all.
    if (typeof window !== 'undefined' && window.visualViewport) {
        window.visualViewport.dispatchEvent(new Event('resize', { bubbles: false, cancelable: false }));
    }
}

// ── WindowOrWorkerGlobalScope: window IS the real global object (HTML LS) ──
// In a real browser self === window === globalThis === the JS engine's own
// global object — so ANY property a script assigns via `window.foo = ...` /
// `self.foo = ...` is automatically reachable afterward as a bare, unqualified
// `foo` identifier. Up to this point `window` has been built as a plain object
// literal (see `var window = {...}` above), merely cross-referenced with
// `globalThis` for a hardcoded list of names (`self`, `addEventListener`, …
// this was BUG-233's fix). That only covers names known in advance — dynamic
// assignments (e.g. `testharness.js`'s `expose(fn, name)`, which does
// `window[name] = fn`, or any real-world `window.foo = ...; foo()` pattern)
// stayed invisible as bare identifiers, because `window` and the true global
// object were two different objects (BUG-280).
//
// Fix: copy every property built onto `window` so far onto `globalThis` once,
// then repoint `window` to literally BE `globalThis`. From here on `window`
// and the engine's real global object are the SAME reference, so later
// `window.foo = ...` writes land directly on the global object and are
// bare-reachable — no finite alias list needed.
//
// Copy accessors (get/set) via `defineProperty` and plain values via assignment
// — two different copy strategies, both needed:
//  - `Object.assign` alone would invoke every getter once and copy the
//    resulting *value* (e.g. `scrollY`/`pageYOffset` call
//    `_lumen_get_page_scroll_y()` on every read), freezing it as a static
//    data property and silently breaking the live binding — so accessors need
//    `defineProperty` to carry the getter/setter itself across.
//  - `defineProperty` for EVERY property would instead break plain values
//    that already exist on `globalThis` as non-configurable (but writable)
//    data properties — e.g. quickjs-ng's built-in `addEventListener` —
//    because `defineProperty` fails when the target's existing descriptor
//    isn't configurable, even to set the same kind of value. Plain
//    assignment (`globalThis[k] = ...`) only invokes [[Set]], which is
//    exactly what non-configurable-but-writable globals still allow.
(function() {
    var descs = Object.getOwnPropertyDescriptors(window);
    // BUG-753 срез 2: engine internals listed on the `window` literal above
    // (`_lumen_dispatch_*`, `_lumen_pump_*`, …) are already reachable through the
    // internal container — copying them would put them back on the page's global.
    var INTERNAL_KEY = /^__|^_+lumen/i;
    for (var k in descs) {
        if (INTERNAL_KEY.test(k)) continue;
        var d = descs[k];
        if (d.get || d.set) {
            Object.defineProperty(globalThis, k, d);
        } else {
            globalThis[k] = d.value;
        }
    }
})();
window = globalThis;
var self = window;
window.self          = window;
window.globalThis    = globalThis;
window.frames        = window;   // no real framesets; self-reference like browsers
window.parent        = window;   // no parent frame
window.length        = 0;        // number of child browsing contexts (frames)
// BUG-588: default for every context, including ones never involved in any
// frame relationship — `_lumen_frame_install_hierarchy` (frame_bridge.rs)
// only runs for a context that turns out to be an embedded frame, so a plain
// top-level page never reaches it and `frameElement` stayed `undefined`
// instead of `null`. A plain assignment here is configurable, so that later
// `Object.defineProperty` override for real child frames still applies.
window.frameElement  = null;

// BUG-587: `window` and `top` are `[LegacyUnforgeable] readonly` own
// properties of the global object (HTML LS) — same defect and same fix
// shape as `document` above (`web_api_shim_mid.js`). `self`/`frames`/`parent`
// stay plain data properties: `frames`/`parent` are `[Replaceable]` per spec
// (ordinary overridable properties are the correct shape), and `self` is out
// of this bug's scope (untested by the WPT file this fixes).
//
// The getters read `globalThis`, not the bare `window` identifier: a global
// `var` binding resolves through a [[Get]] on the global object itself, so a
// getter that read `window` would call right back into itself and blow the
// stack the first time anything touched `window.window` or `window.top`.
Object.defineProperty(window, 'window', {
    get: function() { return globalThis; },
    enumerable: true,
    configurable: false,
});
// BUG-1198: `top` is unforgeable, so the frame bridge cannot redefine it for
// an embedded frame's context the way it does `parent`/`frameElement` — it
// installs `_lumen_frame_top` (`frame_bridge.rs::installHierarchyAccessors`)
// and this getter defers to it. Before that `window.top` of every frame was
// the frame itself, and `top.postMessage()` from a frame never left it.
Object.defineProperty(window, 'top', {
    get: function() {
        // Top-level browsing context is itself.
        return typeof _lumen_frame_top === 'function' ? _lumen_frame_top() : globalThis;
    },
    enumerable: true,
    configurable: false,
});

// BUG-1208: `WindowOrWorkerGlobalScope.origin` (HTML LS §8.1.3.5) — the
// Unicode serialization of THIS REALM's own origin, distinct from
// `location.origin` (a plain URL Standard origin of the document's address):
// a non-sandboxed `about:blank`/`about:srcdoc` document's realm origin is
// its PARENT's, while its `location.origin` still serializes the `about:`
// address itself (`"null"`). Rust computes both cases into `_LUMEN_ORIGIN`
// (`v8_runtime.rs::install_dom`'s `realm_origin`, `origin::origin_serialization_for_url`)
// before this shim runs, mirroring `_LUMEN_PAGE_URL`'s injection just above
// this file's `location` setup. `[Replaceable]` per WebIDL default for a
// readonly attribute with no `[SameObject]`/`[LegacyUnforgeable]` — a plain
// getter-only accessor already refuses assignment in strict mode and is
// silently ignored in sloppy mode, matching that.
Object.defineProperty(window, 'origin', {
    get: function() {
        return typeof _LUMEN_ORIGIN !== 'undefined' ? _LUMEN_ORIGIN : 'null';
    },
    enumerable: true,
    configurable: true,
});

// BUG-1801: `Window.status` (HTML LS, the window's status text) — page
// scripts read it as the bare `status` identifier (ebay.com), and without
// this property the identifier throws `ReferenceError: status is not
// defined`. Modern browsers render no status bar, so the value is only
// stored and read back; the initial value is the empty string.
(function() {
    var statusText = '';
    Object.defineProperty(window, 'status', {
        get: function() { return statusText; },
        set: function(v) { statusText = String(v); },
        enumerable: true,
        configurable: true,
    });
})();

// BUG-589: `window` must be a proper WebIDL exotic object — instanceof
// `EventTarget`, `Object.prototype.toString.call(window) === "[object
// Window]"`, and a "global scope polluter" object in its prototype chain
// tagged `[object WindowProperties]` (WebIDL §3.9 named-properties-object,
// HTML LS §7.3.3). Up to now `window`'s own methods (addEventListener &co,
// copied above) made it *behave* like an `EventTarget` without the identity
// ever showing up in the prototype chain — same gap
// `worker_location_navigator_shim.js`'s `WorkerGlobalScope` already closes
// for workers with an identical `Object.setPrototypeOf(globalThis, …)` move;
// own properties shadow the chain, so repointing the prototype here changes
// nothing observable except `instanceof`/`toString`/`getPrototypeOf`.
(function() {
    var windowProperties = Object.create(EventTarget.prototype);
    Object.defineProperty(windowProperties, Symbol.toStringTag, {
        value: 'WindowProperties', writable: false, enumerable: false, configurable: true,
    });
    function Window() { throw new TypeError('Illegal constructor'); }
    Window.prototype = Object.create(windowProperties);
    Object.defineProperty(Window.prototype, Symbol.toStringTag, {
        value: 'Window', writable: false, enumerable: false, configurable: true,
    });
    Object.defineProperty(Window.prototype, 'constructor', {
        value: Window, writable: true, enumerable: false, configurable: true,
    });
    Object.setPrototypeOf(window, Window.prototype);
    // BUG-637: WebIDL §3.7 interface-object shape. A plain assignment made
    // `Window` an enumerable global and left `Window.prototype` writable;
    // the interface object inherits from its parent interface's object.
    Object.defineProperty(Window, 'prototype', {
        writable: false, enumerable: false, configurable: false,
    });
    Object.setPrototypeOf(Window, EventTarget);
    Object.defineProperty(globalThis, 'Window', {
        value: Window, writable: true, enumerable: false, configurable: true,
    });
})();

// BUG-1123: the window and the document hand their own EventTarget methods
// over to the tables `_lumen_et_platform_impl` reads (`web_api_shim_mid.js`)
// and from here on inherit `EventTarget.prototype`'s, as every node already
// does — `window.addEventListener === EventTarget.prototype.addEventListener`,
// which ShadyDOM (youtube) relies on when it copies that prototype's
// descriptors. Done last, after every shim has finished defining or wrapping
// them, so the tables hold the final implementations and a page that later
// wraps `window.addEventListener` around the inherited method cannot turn the
// delegation into a loop. The bare `addEventListener(…)` call still works: an
// identifier lookup on the global object walks its prototype chain, and a
// missing receiver is the global object.
(function() {
    var names = ['addEventListener', 'removeEventListener', 'dispatchEvent'];
    function take(obj) {
        var out = {};
        for (var i = 0; i < names.length; i++) {
            var fn = obj[names[i]];
            out[names[i]] = (typeof fn === 'function' && fn !== EventTarget.prototype[names[i]]) ? fn : null;
            delete obj[names[i]];
        }
        return out;
    }
    _lumen_window_et = take(window);
    _lumen_document_et = take(document);
})();

// WebIDL §3.7.3 (BUG-912): every event interface gets its own @@toStringTag on
// its own prototype (an inherited one would make subclasses answer with the
// base name). Own property already present (ErrorEvent, …) is left alone.
(function() {
    var names = ['UIEvent', 'MouseEvent', 'KeyboardEvent', 'InputEvent', 'FocusEvent',
        'WheelEvent', 'PointerEvent', 'TouchEvent', 'AnimationEvent', 'TransitionEvent',
        'StorageEvent', 'PopStateEvent', 'HashChangeEvent', 'TrackEvent', 'ToggleEvent',
        'CommandEvent', 'InterestEvent', 'ContentVisibilityAutoStateChangeEvent',
        'ErrorEvent', 'PromiseRejectionEvent', 'SubmitEvent', 'PageTransitionEvent',
        'BeforeUnloadEvent', 'MessageEvent', 'MediaQueryListEvent', 'AnimationPlaybackEvent',
        'CloseEvent', 'ProgressEvent', 'CompositionEvent', 'DragEvent', 'ClipboardEvent',
        'FormDataEvent', 'SecurityPolicyViolationEvent'];
    for (var i = 0; i < names.length; i++) {
        var C = globalThis[names[i]];
        if (typeof C !== 'function' || !C.prototype) continue;
        if (Object.prototype.hasOwnProperty.call(C.prototype, Symbol.toStringTag)) continue;
        Object.defineProperty(C.prototype, Symbol.toStringTag,
            { value: names[i], writable: false, enumerable: false, configurable: true });
    }
})();

// COMPAT-CSS-JS (Mozilla 1170774, desktop Chrome): `webkit*` aliases that live
// on `Element`/`Document`/`Window` in Chrome. Pages written against Chrome
// feature-detect them (`el.webkitRequestFullscreen`, `window.webkitURL`) and
// take a dead branch when they are missing. Each alias is the same function
// object as its unprefixed twin.
(function() {
    function def(target, name, desc) {
        if (!target || Object.prototype.hasOwnProperty.call(target, name)) return;
        desc.enumerable = false; desc.configurable = true;
        Object.defineProperty(target, name, desc);
    }
    function alias(target, name, from) {
        var fn = target && target[from];
        if (typeof fn === 'function') def(target, name, { value: fn, writable: true });
    }
    function owner(obj, prop) {
        for (var o = obj; o; o = Object.getPrototypeOf(o)) {
            if (Object.prototype.hasOwnProperty.call(o, prop)) return o;
        }
        return null;
    }
    var ep = (typeof Element === 'function') ? Element.prototype : null;
    alias(ep, 'webkitMatchesSelector', 'matches');
    alias(ep, 'webkitRequestFullscreen', 'requestFullscreen');
    alias(ep, 'webkitRequestFullScreen', 'requestFullscreen');

    var dp = owner(document, 'fullscreenElement') || document;
    alias(dp, 'webkitExitFullscreen', 'exitFullscreen');
    alias(dp, 'webkitCancelFullScreen', 'exitFullscreen');
    var getters = {
        webkitFullscreenElement: function() { return this.fullscreenElement; },
        webkitCurrentFullScreenElement: function() { return this.fullscreenElement; },
        webkitFullscreenEnabled: function() { return this.fullscreenEnabled; },
        webkitIsFullScreen: function() { return this.fullscreenElement !== null; },
    };
    for (var g in getters) def(dp, g, { get: getters[g] });
    def(dp, 'onwebkitfullscreenchange', { get: function() { return null; }, set: function() {} });
    def(dp, 'onwebkitfullscreenerror', { get: function() { return null; }, set: function() {} });

    var w = globalThis;
    def(w, 'webkitURL', { value: w.URL, writable: true });
    def(w, 'webkitRequestAnimationFrame', { value: w.requestAnimationFrame, writable: true });
    def(w, 'webkitCancelAnimationFrame', { value: w.cancelAnimationFrame, writable: true });
    def(w, 'webkitCancelRequestAnimationFrame', { value: w.cancelAnimationFrame, writable: true });

    // Blink's legacy-prefixed event aliases (`EventTarget::FireEventListeners`
    // + `LegacyTypeName`): the event is dispatched once under its standard
    // name; listeners registered under the prefixed name run only on a target
    // that has no listener for the standard name, so the common
    // `'webkitTransitionEnd transitionend'` double-binding fires once.
    // `event.type` stays the standard name.
    var LEGACY = {
        transitionend: 'webkitTransitionEnd',
        animationstart: 'webkitAnimationStart',
        animationend: 'webkitAnimationEnd',
        animationiteration: 'webkitAnimationIteration',
        fullscreenchange: 'webkitfullscreenchange',
        fullscreenerror: 'webkitfullscreenerror',
    };
    var orig = _lumen_invoke_at;
    _lumen_invoke_at = function(nid, event, capture) {
        var legacy = LEGACY[event.type];
        if (legacy === undefined || nid === _LUMEN_WIN_LISTENER_NID) {
            return orig(nid, event, capture);
        }
        var store = capture ? _lumen_capture_listeners : _lumen_listeners;
        var std = store[String(nid) + ':' + event.type];
        var old = store[String(nid) + ':' + legacy];
        if ((std && std.length) || !old || !old.length) return orig(nid, event, capture);
        // Reuse the generic invoker: it keys the registry by `event.type`.
        var std_type = event.type;
        try { store[String(nid) + ':' + std_type] = old; return orig(nid, event, capture); }
        finally {
            if (std) store[String(nid) + ':' + std_type] = std;
            else delete store[String(nid) + ':' + std_type];
        }
    };
})();
