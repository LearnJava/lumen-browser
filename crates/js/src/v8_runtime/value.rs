//! Конвертеры значений V8 ↔ [`lumen_core::JsValue`] (`from_v8`/`to_v8`),
//! разбор исключения в [`lumen_core::JsError`] (`v8_err`) и пара
//! сериализаторов, на которых стоит `suspend()`/`resume()` кучи.
//!
//! Вынесено из `v8_runtime.rs` батчем SPLIT-JS5.

use super::*;

/// [`v8::ValueSerializerImpl`] with no custom host-object support: any
/// non-cloneable value (a `Function`, mainly — F1 in the migration brief)
/// throws `DataCloneError` via V8's default clone algorithm, which the
/// `suspend()` loop catches (`TryCatch::has_caught`) and skips per candidate
/// value.
pub(super) struct LumenValueSerializerImpl;

impl v8::ValueSerializerImpl for LumenValueSerializerImpl {
    fn throw_data_clone_error<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        message: v8::Local<'s, v8::String>,
    ) {
        let exc = v8::Exception::error(scope, message);
        scope.throw_exception(exc);
    }
}

/// [`v8::ValueDeserializerImpl`] with all defaults — `resume()` only ever
/// reads plain data (no host objects), so `read_host_object` is never
/// actually invoked.
pub(super) struct LumenValueDeserializerImpl;

impl v8::ValueDeserializerImpl for LumenValueDeserializerImpl {}

// ── Value converters ──────────────────────────────────────────────────────────

/// Max object/array nesting depth `from_v8` will walk before giving up on a
/// branch (BUG-633). JS-controlled values can be arbitrarily deep or cyclic —
/// e.g. WPT's `testharness.js` `Test` objects embed
/// `test.eventExpectations_.test_ === test` — and an unbounded recursive walk
/// can drive the Rust call stack (and V8 allocations happening on it) deep
/// enough that a GC triggered mid-walk fails V8's own
/// `isolate_->IsOnCentralStack()` invariant and takes down the whole process
/// via `V8_Fatal`, instead of surfacing as a catchable `JsError`.
pub(super) const FROM_V8_MAX_DEPTH: usize = 64;

/// Max object/array nodes `from_v8` will visit in one call, independent of
/// depth (BUG-978). A wrapper type whose getters rebuild a fresh JS object on
/// every read (e.g. the uncached `CSSStyleSheet`/`CSSRule` wrappers in
/// `web_api_shim_mid.js` — CSSOM-1/CSSOM-5's documented "nothing here is
/// cached" tradeoff) gives every node on a cyclic path a new
/// `get_identity_hash()`, so [`FROM_V8_MAX_DEPTH`]'s cycle detector never
/// fires: the walk is still finite (depth still caps it), but 64 levels of
/// live V8 getter calls on a ~300-own-property object is enough allocation to
/// exhaust the isolate's heap and crash the process via fatal V8 OOM before
/// the depth cap is ever reached. This budget bounds the walk by total work
/// done, not just how deep one path goes, so it catches wide/dense fan-out
/// the same way depth catches long chains.
pub(super) const FROM_V8_MAX_VISITED: usize = 20_000;

/// Convert a V8 `Local<Value>` to a `JsValue`.
///
/// `scope` must be a `&PinScope<'s, '_>` (= `PinnedRef<HandleScope<'_, Context>>`).
/// Any scope that deref-coerces to one is accepted (e.g. `&mut PinnedRef<TryCatch<…>>`).
pub(super) fn from_v8<'s>(scope: &v8::PinScope<'s, '_>, val: v8::Local<'s, v8::Value>) -> JsResult<JsValue> {
    let mut ancestors = Vec::new();
    let mut visited = 0usize;
    from_v8_bounded(scope, val, &mut ancestors, &mut visited)
}

/// True if a path entry has `hash` AND is the same object per `same`.
/// The identity hash is only a bucket key (V8 gives no uniqueness
/// guarantee), so a bare hash match must not be taken for a cycle (BUG-1200).
fn on_path<T>(path: &[(std::num::NonZeroI32, T)], hash: std::num::NonZeroI32, same: impl Fn(&T) -> bool) -> bool {
    path.iter().any(|(h, t)| *h == hash && same(t))
}

/// Depth/cycle/budget-guarded worker behind [`from_v8`]. `ancestors` holds
/// the identity hash and handle of every object/array currently being walked on the
/// current path (push on entry, pop on exit) so a self-reference anywhere in
/// the chain is caught instead of recursed into forever. `visited` counts
/// every object/array node entered across the whole call, capped by
/// [`FROM_V8_MAX_VISITED`] regardless of depth (BUG-978).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(super) fn from_v8_bounded<'s>(
    scope: &v8::PinScope<'s, '_>,
    val: v8::Local<'s, v8::Value>,
    ancestors: &mut Vec<(std::num::NonZeroI32, v8::Local<'s, v8::Value>)>,
    visited: &mut usize,
) -> JsResult<JsValue> {
    if val.is_null() || val.is_undefined() {
        return Ok(JsValue::Null);
    }
    if val.is_boolean() {
        return Ok(JsValue::Bool(val.boolean_value(scope)));
    }
    if val.is_number() {
        return Ok(JsValue::Number(val.number_value(scope).unwrap_or(f64::NAN)));
    }
    if val.is_string() {
        let s = val
            .to_string(scope)
            .ok_or_else(|| JsError::Runtime("string conversion failed".into()))?;
        return Ok(JsValue::String(s.to_rust_string_lossy(scope)));
    }
    if val.is_array() {
        let arr: v8::Local<v8::Array> = val.try_into().unwrap();
        let hash = arr.get_identity_hash();
        if ancestors.len() >= FROM_V8_MAX_DEPTH {
            return Ok(JsValue::String("[Max Depth Exceeded]".into()));
        }
        if *visited >= FROM_V8_MAX_VISITED {
            return Ok(JsValue::String("[Max Nodes Exceeded]".into()));
        }
        if on_path(ancestors, hash, |a| a.strict_equals(val)) {
            return Ok(JsValue::String("[Circular]".into()));
        }
        *visited += 1;
        ancestors.push((hash, val));
        let len = arr.length();
        let mut items = Vec::with_capacity(len as usize);
        for i in 0..len {
            let elem = arr
                .get_index(scope, i)
                .ok_or_else(|| JsError::Runtime(format!("array[{i}] is missing")))?;
            items.push(from_v8_bounded(scope, elem, ancestors, visited)?);
        }
        ancestors.pop();
        return Ok(JsValue::Array(items));
    }
    if val.is_object() {
        let obj: v8::Local<v8::Object> = val.try_into().unwrap();
        // Frame facades (`frame_bridge.rs` `frameElem`/`docFacade`/
        // `winFacade`) carry an own `__bid__`; walking their accessor props
        // fires `_lumen_f_*` natives and recurses into the whole peer DOM —
        // one facade never finishes serializing (WPT execution-timing
        // 072–074 livelock). They cannot cross an isolate anyway: emit a
        // compact marker that `peer_global_call_body`/`peer_global_set_body`
        // rehydrate into a real node of the callee's own document.
        if let Some(marker) = crate::v8_compat::frame_facade_marker(scope, obj) {
            return Ok(marker);
        }
        let hash = obj.get_identity_hash();
        if ancestors.len() >= FROM_V8_MAX_DEPTH {
            return Ok(JsValue::String("[Max Depth Exceeded]".into()));
        }
        if *visited >= FROM_V8_MAX_VISITED {
            return Ok(JsValue::String("[Max Nodes Exceeded]".into()));
        }
        if on_path(ancestors, hash, |a| a.strict_equals(val)) {
            return Ok(JsValue::String("[Circular]".into()));
        }
        *visited += 1;
        ancestors.push((hash, val));
        let own_props = obj
            .get_own_property_names(scope, Default::default())
            .ok_or_else(|| JsError::Runtime("get_own_property_names failed".into()))?;
        let mut entries: Vec<(String, JsValue)> = Vec::new();
        for i in 0..own_props.length() {
            let key = own_props.get_index(scope, i).unwrap();
            let key_str = key
                .to_string(scope)
                .ok_or_else(|| JsError::Runtime("property key to_string failed".into()))?
                .to_rust_string_lossy(scope);
            // BUG-662: an own accessor that throws when read off this object
            // (`Foo.prototype = { get x() { return this._a[0]; } }` read with
            // `this` = the bare prototype) must not fail the whole conversion
            // — the script itself ran fine. Every caller runs this under a
            // `TryCatch` (`eval.rs`), so the getter's exception is caught
            // there and never reaches page code; it becomes a marker like
            // `[Circular]` instead.
            let Some(prop_val) = obj.get(scope, key) else {
                entries.push((key_str, JsValue::String("[Getter threw]".into())));
                continue;
            };
            entries.push((key_str, from_v8_bounded(scope, prop_val, ancestors, visited)?));
        }
        ancestors.pop();
        return Ok(JsValue::object(entries));
    }
    Ok(JsValue::Undefined)
}

/// Convert a `JsValue` to a V8 `Local<Value>`.
pub(super) fn to_v8<'s>(scope: &v8::PinScope<'s, '_>, val: JsValue) -> JsResult<v8::Local<'s, v8::Value>> {
    Ok(match val {
        // BUG-442: keep Null and Undefined distinct (see the sibling
        // `jsvalue_to_v8` in `v8_compat.rs` for the full rationale).
        JsValue::Null => v8::null(scope).into(),
        JsValue::Undefined => v8::undefined(scope).into(),
        JsValue::Bool(b) => v8::Boolean::new(scope, b).into(),
        JsValue::Number(n) => v8::Number::new(scope, n).into(),
        JsValue::String(s) => v8::String::new(scope, &s)
            .ok_or_else(|| JsError::Runtime("OOM: string allocation".into()))?
            .into(),
        JsValue::Array(items) => {
            let arr = v8::Array::new(scope, items.len() as i32);
            for (i, item) in items.into_iter().enumerate() {
                let v8_item = to_v8(scope, item)?;
                arr.set_index(scope, i as u32, v8_item);
            }
            arr.into()
        }
        JsValue::Object(entries) => {
            let obj = v8::Object::new(scope);
            for (k, v) in entries {
                let key = v8::String::new(scope, &k)
                    .ok_or_else(|| JsError::Runtime("OOM: key allocation".into()))?;
                let v8_val = to_v8(scope, v)?;
                obj.set(scope, key.into(), v8_val);
            }
            obj.into()
        }
    })
}

/// Extract an error message from a V8 exception value.
pub(super) fn v8_err<'s>(scope: &v8::PinScope<'s, '_>, exc: v8::Local<'s, v8::Value>) -> JsError {
    // Try obj.message first (covers Error instances), fall back to string coercion.
    if let Ok(obj) = v8::Local::<v8::Object>::try_from(exc)
        && let Some(msg_key) = v8::String::new(scope, "message")
        && let Some(msg_val) = obj.get(scope, msg_key.into())
        && msg_val.is_string()
        && let Some(s) = msg_val.to_string(scope)
    {
        return JsError::Runtime(s.to_rust_string_lossy(scope));
    }
    let msg = exc
        .to_string(scope)
        .map(|s| s.to_rust_string_lossy(scope))
        .unwrap_or_else(|| "JS exception".into());
    JsError::Runtime(msg)
}

#[cfg(test)]
mod on_path_tests {
    use super::on_path;
    use std::num::NonZeroI32;

    #[test]
    fn same_hash_different_object_is_not_a_cycle() {
        let h = NonZeroI32::new(7).unwrap();
        let path = [(h, 1u32), (NonZeroI32::new(9).unwrap(), 2)];
        assert!(!on_path(&path, h, |&o| o == 3));
        assert!(on_path(&path, h, |&o| o == 1));
        assert!(!on_path(&path, h, |&o| o == 2), "other hash bucket");
    }
}
