//! Trusted Types API (W3C Trusted Types L2, AA-5 Phase 0).
//!
//! Implements the policy machinery per spec: `trustedTypes.createPolicy(name, rules)`
//! invokes the policy's own rule callbacks (`createHTML`/`createScript`/`createScriptURL`),
//! throws `TypeError` when a rule is missing, registers `"default"` as `defaultPolicy`
//! exactly once (DefaultPolicy guard), and exposes `emptyHTML`/`emptyScript` plus the
//! `getAttributeType`/`getPropertyType` sink tables. Trusted value objects
//! (`TrustedHTML`/`TrustedScript`/`TrustedScriptURL`) carry an internal brand (WeakMap)
//! and are not constructible from page script ("Illegal constructor").
//!
//! Phase 0: most DOM sinks (innerHTML etc.) still accept plain strings and
//! trusted values stringify transparently when assigned. TRUSTEDTYPES-1 срез 1
//! added the first enforced sink — `setTimeout`/`setInterval` string handlers
//! under `require-trusted-types-for 'script'` — via
//! `_lumen_tt_get_compliant_script`. Срез 2 added the HTML sink group
//! (`_lumen_tt_get_compliant_html`, TT L2 §4.1.1's "Get Trusted Type
//! compliant string" run with `expectedType` = `TrustedHTML`): `Element`/
//! `ShadowRoot` `innerHTML`/`outerHTML` setters, `insertAdjacentHTML`,
//! `setHTMLUnsafe`, `Document.write`/`writeln`. Срез 3 adds the remaining
//! table-driven sinks: `Element.setAttribute`/`setAttributeNS` (gated per
//! attribute through `_lumen_tt_get_compliant_attribute_value`, which reuses
//! the §4.4 `getAttributeType` sink table — `on*` → TrustedScript, `iframe
//! srcdoc` → TrustedHTML, `script src` → TrustedScriptURL, everything else
//! untouched), the matching IDL property pair (`HTMLScriptElement.src` via
//! the new `_lumen_tt_get_compliant_script_url`, `HTMLIFrameElement.srcdoc`
//! via `_lumen_tt_get_compliant_html`), and `Range.createContextualFragment`
//! (an HTML sink). Still unenforced: `eval`/`new Function` compile-time
//! interception (needs a V8 `ModifyCodeGenerationFromStrings`-style host
//! hook, not a JS-shim change), and the `<script>` `textContent`/`innerText`/
//! `.text` "internal slot" sinks (HTML LS's script-specific alternative
//! source-text mechanism, distinct from the plain attribute/property sinks
//! above) — see TRUSTEDTYPES-1 in docs/state/ROADMAP.md for the remaining scope.

#[cfg(feature = "v8-backend")]
pub(crate) const TRUSTED_TYPES_SHIM: &str = r#"
// Trusted Types API (W3C TT L2, Phase 0: no sink enforcement).
(function () {
  'use strict';
  // Construction token: only code inside this closure can mint trusted values.
  var SECRET = Symbol('trusted-types-secret');
  // Brand + payload storage; a faked prototype chain without a VALUES entry
  // is rejected by isHTML/isScript/isScriptURL.
  var VALUES = new WeakMap();

  // WebIDL shape helpers: IDL operations/attributes are enumerable, `class`
  // members are not; `toStringTag` is configurable, non-writable.
  function markEnumerable(proto, names) {
    names.forEach(function (n) {
      var desc = Object.getOwnPropertyDescriptor(proto, n);
      desc.enumerable = true;
      Object.defineProperty(proto, n, desc);
    });
  }
  function tag(C, name) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
  }

  // `constructor(...a)` keeps the interface object's `length` at 0 (no IDL
  // constructor); only code holding SECRET can mint instances.
  function makeTrustedClass(className) {
    var C = {
      [className]: class {
        constructor(...a) {
          if (a[0] !== SECRET) throw new TypeError('Illegal constructor');
          VALUES.set(this, String(a[1]));
        }
        toString() {
          if (!VALUES.has(this)) throw new TypeError('Illegal invocation');
          return VALUES.get(this);
        }
        toJSON() {
          if (!VALUES.has(this)) throw new TypeError('Illegal invocation');
          return VALUES.get(this);
        }
      }
    }[className];
    markEnumerable(C.prototype, ['toString', 'toJSON']);
    tag(C, className);
    return C;
  }

  var TrustedHTML = makeTrustedClass('TrustedHTML');
  var TrustedScript = makeTrustedClass('TrustedScript');
  var TrustedScriptURL = makeTrustedClass('TrustedScriptURL');

  var POLICY_RULES = new WeakMap();

  // TT §3.2: invoke the policy's rule callback; missing rule => TypeError.
  function runRule(policy, ruleName, Ctor, args) {
    var rules = POLICY_RULES.get(policy);
    if (!rules) throw new TypeError('Illegal invocation');
    if (args.length < 1) {
      throw new TypeError("Failed to execute '" + ruleName + "' on 'TrustedTypePolicy': 1 argument required, but only 0 present.");
    }
    if (typeof rules[ruleName] !== 'function') {
      throw new TypeError(
        "Policy " + rules.name + "'s TrustedTypePolicyOptions did not specify a '" +
        ruleName + "' member");
    }
    var result = rules[ruleName].apply(undefined, [String(args[0])].concat(Array.prototype.slice.call(args, 1)));
    return new Ctor(SECRET, result);
  }

  class TrustedTypePolicy {
    constructor(...a) {
      if (a[0] !== SECRET) throw new TypeError('Illegal constructor');
      var rules = a[2];
      // Snapshot the three callbacks (spec: options are read once at creation).
      POLICY_RULES.set(this, {
        name: String(a[1]),
        createHTML: rules && rules.createHTML,
        createScript: rules && rules.createScript,
        createScriptURL: rules && rules.createScriptURL
      });
    }
    get name() {
      var r = POLICY_RULES.get(this);
      if (!r) throw new TypeError('Illegal invocation');
      return r.name;
    }
    createHTML(input, ...rest) { return runRule(this, 'createHTML', TrustedHTML, arguments); }
    createScript(input, ...rest) { return runRule(this, 'createScript', TrustedScript, arguments); }
    createScriptURL(input, ...rest) { return runRule(this, 'createScriptURL', TrustedScriptURL, arguments); }
  }
  markEnumerable(TrustedTypePolicy.prototype, ['name', 'createHTML', 'createScript', 'createScriptURL']);
  tag(TrustedTypePolicy, 'TrustedTypePolicy');

  var defaultPolicy = null;
  var EMPTY_HTML = new TrustedHTML(SECRET, '');
  var EMPTY_SCRIPT = new TrustedScript(SECRET, '');

  // TRUSTEDTYPES-1 срез 1: `require-trusted-types-for 'script'` (CSP3/TT L2
  // §4.1), set by the shell from the document's `<meta>` CSP once per
  // navigation — see `crates/shell/src/scripts.rs`.
  var REQUIRE_TT_FOR_SCRIPT = false;
  __lumen_C._lumen_tt_set_require_script = function (v) { REQUIRE_TT_FOR_SCRIPT = !!v; };

  // TT L2 §4.1.1 "Get Trusted Type compliant string", script subset: a
  // `TrustedScript` unwraps as-is; otherwise, under `require-trusted-types-for
  // 'script'`, a plain value must pass through `defaultPolicy.createScript`
  // (args: value, type name, sink name — matches the policy callback contract
  // used by `createPolicy`) or the sink throws. Without the CSP directive the
  // value is used verbatim (TT Phase 0 behaviour, unchanged for pages that
  // never opt in).
  __lumen_C._lumen_tt_get_compliant_script = function (input, sink) {
    if (input instanceof TrustedScript && VALUES.has(input)) return VALUES.get(input);
    var stringified = String(input);
    if (!REQUIRE_TT_FOR_SCRIPT) return stringified;
    if (defaultPolicy) {
      return String(defaultPolicy.createScript(stringified, 'TrustedScript', sink));
    }
    throw new TypeError(sink + " requires a Trusted Script value, no default policy is set.");
  };

  // TRUSTEDTYPES-1 срез 2: the HTML subset of the same §4.1.1 algorithm.
  // The `require-trusted-types-for 'script'` gate is not script-specific —
  // per spec it names the single defined sink *group*, which covers every
  // Trusted Types sink (HTML/Script/ScriptURL alike); `REQUIRE_TT_FOR_SCRIPT`
  // is reused here unchanged, matching the WPT fixtures that set only that
  // one CSP directive and then assert both script and HTML sinks throw.
  // `nullToEmpty` mirrors the IDL: `innerHTML`/`outerHTML`/`setHTMLUnsafe`
  // carry `[LegacyNullToEmptyString]` (DOM Parsing InnerHTML mixin) so a bare
  // `null` becomes '', while `insertAdjacentHTML`'s plain-`DOMString`
  // parameter stringifies `null` to the literal text "null" like any other
  // non-HTML-sink DOM API — both behaviours are asserted by the WPT fixtures
  // in tests/wpt/trusted-types/ (e.g. `HTMLElement-generic.html` vs.
  // `block-string-assignment-to-Element-insertAdjacentHTML.html`).
  __lumen_C._lumen_tt_get_compliant_html = function (input, sink, nullToEmpty) {
    if (input instanceof TrustedHTML && VALUES.has(input)) return VALUES.get(input);
    var stringified = (input === null && nullToEmpty) ? '' : String(input);
    if (!REQUIRE_TT_FOR_SCRIPT) return stringified;
    if (defaultPolicy) {
      return String(defaultPolicy.createHTML(stringified, 'TrustedHTML', sink));
    }
    throw new TypeError(sink + " requires a Trusted HTML value, no default policy is set.");
  };

  // TRUSTEDTYPES-1 срез 3: the ScriptURL subset of the same §4.1.1 algorithm
  // (TT L2 §4.1.1 "Get Trusted Type compliant string", expectedType =
  // TrustedScriptURL) — needed by the attribute-sink group below (`script.src`
  // as an attribute/property) and by any future navigational sink.
  __lumen_C._lumen_tt_get_compliant_script_url = function (input, sink) {
    if (input instanceof TrustedScriptURL && VALUES.has(input)) return VALUES.get(input);
    var stringified = String(input);
    if (!REQUIRE_TT_FOR_SCRIPT) return stringified;
    if (defaultPolicy) {
      return String(defaultPolicy.createScriptURL(stringified, 'TrustedScriptURL', sink));
    }
    throw new TypeError(sink + " requires a Trusted Script URL value, no default policy is set.");
  };

  // TRUSTEDTYPES-1 срез 7: the eval()-specific subset of the same §4.1.1
  // algorithm, called from the native `ModifyCodeGenerationFromStrings`
  // hook (`crates/js/src/v8_runtime/codegen_hook.rs`) rather than from a
  // DOM-sink shim wrapper — `eval`/`new Function` compile a string inside
  // V8's own built-ins, which no JS-level interposition can reach.
  //
  // Returns `null` for "not a compile-time concern": anything that isn't a
  // string and isn't a `TrustedScript` (`eval(42)`, `eval({})`,
  // `eval(null)`, ...) — HTML/ECMA-262 never runs the TT check on those,
  // they're returned to the caller unevaluated. Returns the source string to
  // actually compile otherwise, or throws.
  //
  // `eval()`'s own extra rule (TT L2 §4.1.1 note, WPT
  // `eval-csp-tt-default-policy-mutate.html`): unlike every other sink, the
  // default policy's return value must be *identical* to the original
  // string, or the call fails — a transforming default policy is fine for
  // `innerHTML`/`setAttribute`/etc. but not for dynamic code, since there is
  // no later point to re-inject a modified script the way there is for
  // e.g. `<script src>`.
  __lumen_C._lumen_tt_get_compliant_script_for_codegen = function (input, sink) {
    if (input instanceof TrustedScript && VALUES.has(input)) return VALUES.get(input);
    if (typeof input !== 'string') return null;
    if (!REQUIRE_TT_FOR_SCRIPT) return input;
    if (!defaultPolicy) {
      throw new TypeError(sink + " requires a Trusted Script value, no default policy is set.");
    }
    var compliant = String(defaultPolicy.createScript(input, 'TrustedScript', sink));
    if (compliant !== input) {
      throw new TypeError(sink + ": the default policy's createScript must return the exact source string for eval().");
    }
    return compliant;
  };

  // "Get Trusted Types compliant attribute value" run together — the entry
  // point `Element.setAttribute`/`setAttributeNS` call for every attribute
  // write, HTML/Script/ScriptURL alike. `getAttributeType` (TT §4.4's sink
  // table above) says which trusted interface (if any) the attribute expects;
  // an attribute outside that table (the overwhelming majority — `id`,
  // `class`, `href` on a plain `<a>`, ...) is untouched, matching Phase 0
  // behaviour. Sink naming mirrors the two spec-table entries this shim
  // knows by tag+attribute (`HTMLIFrameElement srcdoc`, `HTMLScriptElement
  // src`); every other TrustedScript sink (the `on*` handler family, per
  // GlobalEventHandlers) reports as the generic `Element <attrName>`, which
  // is what the WPT fixtures (`GlobalEventHandlers-onclick.html`,
  // `get-trusted-types-compliant-attribute-value.html`) assert for `onclick`.
  __lumen_C._lumen_tt_get_compliant_attribute_value = function (tagLower, attrLower, value, elementNs, attrNs) {
    var type = factory.getAttributeType(tagLower, attrLower, elementNs, attrNs);
    if (type === null) return String(value);
    var sink;
    if (tagLower === 'iframe' && attrLower === 'srcdoc') sink = 'HTMLIFrameElement srcdoc';
    else if (tagLower === 'script' && attrLower === 'src') sink = 'HTMLScriptElement src';
    else if (tagLower === 'script' && attrLower === 'href') sink = 'SVGScriptElement href';
    else sink = 'Element ' + attrLower;
    if (type === 'TrustedHTML') return _lumen_tt_get_compliant_html(value, sink, false);
    if (type === 'TrustedScript') return _lumen_tt_get_compliant_script(value, sink);
    return _lumen_tt_get_compliant_script_url(value, sink);
  };

  // TrustedTypePolicyFactory (the window.trustedTypes singleton).
  var FACTORIES = new WeakSet();
  function brandCheck(o) {
    if (!FACTORIES.has(o)) throw new TypeError('Illegal invocation');
  }
  class TrustedTypePolicyFactory {
    constructor(...a) {
      if (a[0] !== SECRET) throw new TypeError('Illegal constructor');
      FACTORIES.add(this);
    }
    createPolicy(name, rules = undefined) {
      brandCheck(this);
      if (arguments.length < 1) throw new TypeError("Failed to execute 'createPolicy': 1 argument required, but only 0 present.");
      name = String(name);
      // DefaultPolicy guard: "default" is registered once; a second
      // registration throws (TT §4.3). Duplicate non-default names are
      // allowed without a CSP trusted-types directive (Phase 0: no CSP).
      if (name === 'default') {
        if (defaultPolicy) throw new TypeError('Policy with name "default" already exists');
        defaultPolicy = new TrustedTypePolicy(SECRET, name, rules);
        return defaultPolicy;
      }
      return new TrustedTypePolicy(SECRET, name, rules);
    }
    get defaultPolicy() { brandCheck(this); return defaultPolicy; }
    // Brand checks: instanceof alone is forgeable via Object.create.
    isHTML(v) { brandCheck(this); return v instanceof TrustedHTML && VALUES.has(v); }
    isScript(v) { brandCheck(this); return v instanceof TrustedScript && VALUES.has(v); }
    isScriptURL(v) { brandCheck(this); return v instanceof TrustedScriptURL && VALUES.has(v); }
    get emptyHTML() { brandCheck(this); return EMPTY_HTML; }
    get emptyScript() { brandCheck(this); return EMPTY_SCRIPT; }
    // TT §4.4 sink tables (minimal Phase 0 subset).
    // TT §4.4 sink tables (spec algorithm: "Get Trusted Type data for
    // attribute" — takes elementNs/attrNs; default undefined ns normalizes to
    // null/HTML for the common call sites that omit them, matching every WPT
    // fixture that calls `getAttributeType(tag, attr)` with no namespace and
    // expects the plain-HTML table).
    getAttributeType(tagName, attribute, elementNs = null, attrNs = null) {
      brandCheck(this);
      if (arguments.length < 2) throw new TypeError("Failed to execute 'getAttributeType': 2 arguments required.");
      tagName = String(tagName).toLowerCase();
      attribute = String(attribute).toLowerCase();
      // Normalize: undefined/null/'' element namespace means "no namespace"
      // for on*/srcdoc/src (HTML elements), but SVG's own namespace URI must
      // be compared literally for the SVG-script/href entry below.
      var elemNsNorm = (elementNs === undefined || elementNs === null) ? null : String(elementNs);
      var attrNsNorm = (attrNs === undefined || attrNs === null || attrNs === '') ? null : String(attrNs);
      if (attribute.length > 2 && attribute.indexOf('on') === 0) {
        // Event handler content attributes: valid on the null attribute
        // namespace, and only for elements in the HTML/SVG/MathML namespaces
        // (the three namespaces HTML LS defines event handler content
        // attributes for) — an element in an arbitrary namespace (e.g. a
        // custom XML vocabulary) does not get this sink at all. `elemNsNorm`
        // is `null` only for the no-namespace call form; a real HTML element
        // carries the XHTML namespace URI and must count as HTML too.
        if (attrNsNorm !== null) return null;
        if (elemNsNorm !== null &&
            elemNsNorm !== 'http://www.w3.org/1999/xhtml' &&
            elemNsNorm !== 'http://www.w3.org/2000/svg' &&
            elemNsNorm !== 'http://www.w3.org/1998/Math/MathML') {
          return null;
        }
        return 'TrustedScript';
      }
      if (tagName === 'iframe' && attribute === 'srcdoc' &&
          (elemNsNorm === null || elemNsNorm === 'http://www.w3.org/1999/xhtml') &&
          attrNsNorm === null) return 'TrustedHTML';
      if (tagName === 'script' && attribute === 'src' &&
          (elemNsNorm === null || elemNsNorm === 'http://www.w3.org/1999/xhtml') &&
          attrNsNorm === null) return 'TrustedScriptURL';
      if (tagName === 'script' && attribute === 'href' &&
          elemNsNorm === 'http://www.w3.org/2000/svg' &&
          (attrNsNorm === null || attrNsNorm === 'http://www.w3.org/1999/xlink')) {
        return 'TrustedScriptURL';
      }
      return null;
    }
    getPropertyType(tagName, property, elementNs = null) {
      brandCheck(this);
      if (arguments.length < 2) throw new TypeError("Failed to execute 'getPropertyType': 2 arguments required.");
      tagName = String(tagName).toLowerCase();
      property = String(property);
      if (property === 'innerHTML' || property === 'outerHTML') return 'TrustedHTML';
      if (tagName === 'script') {
        if (property === 'src') return 'TrustedScriptURL';
        if (property === 'text' || property === 'textContent' || property === 'innerText') {
          return 'TrustedScript';
        }
      }
      return null;
    }
  }
  markEnumerable(TrustedTypePolicyFactory.prototype, ['createPolicy', 'isHTML', 'isScript', 'isScriptURL', 'emptyHTML', 'emptyScript', 'getAttributeType', 'getPropertyType', 'defaultPolicy']);
  tag(TrustedTypePolicyFactory, 'TrustedTypePolicyFactory');
  var factory = new TrustedTypePolicyFactory(SECRET);

  var ifaces = { TrustedHTML: TrustedHTML, TrustedScript: TrustedScript,
    TrustedScriptURL: TrustedScriptURL, TrustedTypePolicy: TrustedTypePolicy,
    TrustedTypePolicyFactory: TrustedTypePolicyFactory };
  [globalThis].concat(typeof window !== 'undefined' && window !== globalThis ? [window] : []).forEach(function (g) {
    Object.keys(ifaces).forEach(function (k) {
      Object.defineProperty(g, k, { value: ifaces[k], writable: true, configurable: true, enumerable: false });
    });
    // readonly attribute on the global object (WebIDL [Global]).
    Object.defineProperty(g, 'trustedTypes', {
      get: function trustedTypes() { return factory; }, set: undefined, configurable: true, enumerable: true
    });
  });
})();
"#;
