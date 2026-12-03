//! Functional `canvas.getContext('webgl')` bindings (task #28, §7F).
//!
//! Wires the WebGL 1.0 JS API to [`lumen_paint::SoftwareWebGl`], the CPU
//! "GPU pipeline" backend. Unlike a fingerprint-only shim, the context
//! returned here is *functional*:
//! `createBuffer`/`bindBuffer`/`bufferData`, `createShader`/`compileShader`/
//! `createProgram`/`linkProgram`/`useProgram`, `vertexAttribPointer`/
//! `enableVertexAttribArray`, `uniform4f`, `clearColor`/`clear`, `viewport`,
//! `drawArrays`/`drawElements` and `readPixels` all drive a real software
//! rasterizer whose pixels can be read back. `clear`/`drawArrays`/
//! `drawElements` also *present*: they push the framebuffer into the backing
//! `<canvas>` element's `canvas2d` buffer (see [`present`]), the same
//! `canvas:{nid}` the shell composites into the page — so a WebGL canvas is
//! visible on screen, not just readable via `readPixels`.
//!
//! # State model
//!
//! Each `getContext('webgl')` call allocates a [`SoftwareWebGl`] in a
//! per-thread registry, keyed by an opaque context id. The QuickJS runtime is
//! single-threaded per context, and Web Workers each run on their own thread
//! with their own runtime, so a `thread_local` registry gives correct
//! per-runtime isolation. Contexts are not freed on canvas GC — acceptable for
//! a software stub; long-lived pages create few WebGL contexts.
//!
//! # Fingerprint normalization (ADR-007 Layer 4)
//!
//! The JS context preserves the anti-fingerprinting guarantees of the old
//! shim: `getParameter(UNMASKED_VENDOR_WEBGL / UNMASKED_RENDERER_WEBGL)` and
//! `getParameter(VENDOR / RENDERER)` return the normalized `GpuFingerprint`
//! strings, and `canvas.toDataURL()` / `toBlob()` stay blank to defeat pixel
//! hashing.

// The registry/`with_ctx` helpers below are reachable only through
// `install_webgl_canvas_v8` (the rquickjs twin was removed in S12b-B21) —
// gated so a default (non-v8) build doesn't trip `dead_code`.
#[cfg(feature = "v8-backend")]
use std::cell::{Cell, RefCell};
#[cfg(feature = "v8-backend")]
use std::collections::HashMap;

use lumen_paint::webgl;
#[cfg(feature = "v8-backend")]
use lumen_paint::webgl::SoftwareWebGl;

/// A registered WebGL context plus the page `<canvas>` DOM node it presents
/// into (`nid`, `HTMLCanvasElement.__nid__`). `nid` is `None` for contexts
/// created without a backing element (unit tests' `install_minimal_dom`).
#[cfg(feature = "v8-backend")]
struct WebGlEntry {
    gl: SoftwareWebGl,
    nid: Option<u32>,
}

#[cfg(feature = "v8-backend")]
thread_local! {
    /// Per-thread WebGL context registry, keyed by opaque context id.
    static CONTEXTS: RefCell<HashMap<u32, WebGlEntry>> = RefCell::new(HashMap::new());
    /// Monotonic context-id allocator (shared across runtimes on one thread).
    static NEXT_ID: Cell<u32> = const { Cell::new(1) };
}

/// Run `f` against the `SoftwareWebGl` for `id`, returning `default` if absent.
#[cfg(feature = "v8-backend")]
fn with_ctx<R>(id: u32, default: R, f: impl FnOnce(&mut SoftwareWebGl) -> R) -> R {
    CONTEXTS.with(|c| match c.borrow_mut().get_mut(&id) {
        Some(entry) => f(&mut entry.gl),
        None => default,
    })
}

/// Flip the framebuffer from WebGL's bottom-left origin to the top-left
/// origin `canvas2d::present_rgba` expects (same flip `gl.readPixels` already
/// does in [`WEBGL_SHIM`], just for the whole buffer instead of a sub-rect).
#[cfg(feature = "v8-backend")]
fn flip_rows_rgba(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let stride = w * 4;
    let mut out = vec![0u8; pixels.len()];
    for row in 0..h {
        let src_row = h - 1 - row;
        let src = &pixels[src_row * stride..src_row * stride + stride];
        let dst = &mut out[row * stride..row * stride + stride];
        dst.copy_from_slice(src);
    }
    out
}

/// Present the current framebuffer of context `id` into its backing
/// `<canvas>` (see [`WebGlEntry::nid`]), if it has one. Called after every
/// draw call that can change the framebuffer (`clear`, `drawArrays`), mirroring
/// `offscreen_canvas.rs::flush_dirty`'s dirty-then-upload model: repeated
/// presents within one frame simply overwrite the same `canvas2d` buffer
/// before the shell's once-per-tick `flush_dirty` drains it.
#[cfg(feature = "v8-backend")]
fn present(id: u32) {
    let frame = CONTEXTS.with(|c| {
        c.borrow().get(&id).and_then(|entry| {
            entry.nid.map(|nid| {
                let w = entry.gl.width();
                let h = entry.gl.height();
                (nid, w, h, flip_rows_rgba(entry.gl.pixels(), w, h))
            })
        })
    });
    if let Some((nid, w, h, rgba)) = frame {
        crate::canvas2d::present_rgba(nid, w, h, &rgba);
    }
}

/// Re-export of backend mode constants for callers/tests that build draw calls
/// in Rust (mirrors `lumen_paint::webgl`).
pub use webgl::{ARRAY_BUFFER, COLOR_BUFFER_BIT, FRAGMENT_SHADER, TRIANGLES, VERTEX_SHADER};

/// JavaScript shim: builds a functional WebGL context object that forwards to
/// the `_lumen_webgl_*` natives, and intercepts
/// `document.createElement('canvas')` to extend `getContext` with the WebGL
/// context types. The interception must *delegate* every other `contextType`
/// to the accessor the element factory (`dom.rs::WEB_API_SHIM`) already
/// installed — this shim runs last, so anything it overwrites outright is gone
/// for good (BUG-348).
#[cfg(feature = "v8-backend")]
const WEBGL_SHIM: &str = r#"(function() {
  var _vendor   = (typeof _LUMEN_GPU_VENDOR   !== 'undefined') ? _LUMEN_GPU_VENDOR   : 'Google Inc. (Intel)';
  var _renderer = (typeof _LUMEN_GPU_RENDERER !== 'undefined') ? _LUMEN_GPU_RENDERER : 'ANGLE (Intel, Intel(R) Iris(R) Plus Graphics (0x00008A52) Direct3D11 vs_5_0 ps_5_0, D3D11)';

  // Opaque GL object wrappers carry the backend handle in `__wid`.
  function _wrap(n) { return n ? { __wid: n } : null; }
  function _unwrap(o) {
    if (o == null) return 0;
    if (typeof o === 'number') return o;
    return o.__wid || 0;
  }

  // BUG-711: the context needs a nameable identity - `gl instanceof
  // WebGLRenderingContext` must evaluate, and `webgl2` must differ from `webgl`.
  // Both constructors are non-constructible (WebIDL: no constructor operation).
  function _defineCtxClass(name) {
    var C = function() { throw new TypeError('Illegal constructor'); };
    Object.defineProperty(C, 'name', { value: name, configurable: true });
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    Object.defineProperty(C.prototype, 'constructor', { value: C, writable: true, configurable: true });
    Object.defineProperty(globalThis, name, { value: C, writable: true, configurable: true });
    return C;
  }
  var _GL1 = _defineCtxClass('WebGLRenderingContext');
  var _GL2 = _defineCtxClass('WebGL2RenderingContext');

  // BUG-1829: WebIDL surface — constants and methods live on the two context
  // prototypes (as in Chrome), while each context instance carries only
  // internal state in a WeakMap, so `Object.getOwnPropertyNames(gl)` stays
  // empty like a real `WebGLRenderingContext`.
  var _glStates = new WeakMap();

  function _glState(self) {
    var st = _glStates.get(self);
    if (st === undefined) {
      throw new TypeError("Failed to execute on 'WebGLRenderingContext': Illegal invocation");
    }
    return st;
  }

  function _locVal(location) {
    if (location == null) return -1;
    if (typeof location === 'number') return location;
    return (typeof location.__loc === 'number') ? location.__loc : -1;
  }

  var _GL_CONSTS = {
    // ── Primitive modes ──
    POINTS: 0x0000, LINES: 0x0001, LINE_LOOP: 0x0002, LINE_STRIP: 0x0003,
    TRIANGLES: 0x0004, TRIANGLE_STRIP: 0x0005, TRIANGLE_FAN: 0x0006,
    // ── Buffers ──
    ARRAY_BUFFER: 0x8892, ELEMENT_ARRAY_BUFFER: 0x8893,
    STATIC_DRAW: 0x88E4, DYNAMIC_DRAW: 0x88E8, STREAM_DRAW: 0x88E0,
    // ── Clear bits ──
    DEPTH_BUFFER_BIT: 0x0100, STENCIL_BUFFER_BIT: 0x0400, COLOR_BUFFER_BIT: 0x4000,
    // ── Types ──
    BYTE: 0x1400, UNSIGNED_BYTE: 0x1401, SHORT: 0x1402, UNSIGNED_SHORT: 0x1403,
    INT: 0x1404, UNSIGNED_INT: 0x1405, FLOAT: 0x1406,
    // ── Shaders / programs ──
    FRAGMENT_SHADER: 0x8B30, VERTEX_SHADER: 0x8B31,
    COMPILE_STATUS: 0x8B81, LINK_STATUS: 0x8B82, VALIDATE_STATUS: 0x8B83,
    // ── Capabilities (accepted, no-op) ──
    DEPTH_TEST: 0x0B71, BLEND: 0x0BE2, CULL_FACE: 0x0B44, SCISSOR_TEST: 0x0C11,
    // ── Pixel formats ──
    RGB: 0x1907, RGBA: 0x1908,
    // ── Textures ──
    TEXTURE_2D: 0x0DE1,
    TEXTURE0: 0x84C0, TEXTURE1: 0x84C1, TEXTURE2: 0x84C2, TEXTURE3: 0x84C3,
    TEXTURE4: 0x84C4, TEXTURE5: 0x84C5, TEXTURE6: 0x84C6, TEXTURE7: 0x84C7,
    // ── getParameter pnames ──
    VENDOR: 0x1F00, RENDERER: 0x1F01, VERSION: 0x1F02, SHADING_LANGUAGE_VERSION: 0x8B8C,
    MAX_TEXTURE_SIZE: 0x0D33, MAX_VIEWPORT_DIMS: 0x0D3A,
    MAX_VERTEX_ATTRIBS: 0x8869, MAX_COMBINED_TEXTURE_IMAGE_UNITS: 0x8B4D,
    MAX_VERTEX_UNIFORM_VECTORS: 0x8DFB, MAX_VARYING_VECTORS: 0x8DFC,
    MAX_FRAGMENT_UNIFORM_VECTORS: 0x8DFD, MAX_CUBE_MAP_TEXTURE_SIZE: 0x851C,
    MAX_RENDERBUFFER_SIZE: 0x84E8, MAX_VERTEX_TEXTURE_IMAGE_UNITS: 0x8B4C,
    MAX_TEXTURE_IMAGE_UNITS: 0x8872, MAX_SAMPLES: 0x8D57,
    ALIASED_LINE_WIDTH_RANGE: 0x846E, ALIASED_POINT_SIZE_RANGE: 0x846D,
    RED_BITS: 0x0D52, GREEN_BITS: 0x0D53, BLUE_BITS: 0x0D54,
    ALPHA_BITS: 0x0D55, DEPTH_BITS: 0x0D56, STENCIL_BITS: 0x0D57,
    SUBPIXEL_BITS: 0x0D50, SAMPLES: 0x80A9, SAMPLE_BUFFERS: 0x80A8,
    UNMASKED_VENDOR_WEBGL: 0x9245, UNMASKED_RENDERER_WEBGL: 0x9246
  };
  // WebGL 2.0 §3.1: pixel formats, buffer targets and query object enums
  // that only a `webgl2` context exposes. Left off `webgl` contexts so
  // `gl.UNIFORM_BUFFER === undefined` there, matching the spec's "context
  // creation parameters differ by type" rather than aliasing both onto one
  // enum table (WebGL 1.0 contexts never see UBOs, so scripts feature-detect
  // WebGL2 by checking these are defined).
  var _GL2_CONSTS = {
    RGBA8: 0x8058,
    HALF_FLOAT: 0x140B,
    UNIFORM_BUFFER: 0x8A11,
    PIXEL_PACK_BUFFER: 0x88EB,
    PIXEL_UNPACK_BUFFER: 0x88EC,
    COPY_READ_BUFFER: 0x8F36,
    COPY_WRITE_BUFFER: 0x8F37,
    TRANSFORM_FEEDBACK_BUFFER: 0x8C8E,
    SYNC_GPU_COMMANDS_COMPLETE: 0x9117,
    SYNC_FLUSH_COMMANDS_BIT: 0x00000001,
    ALREADY_SIGNALED: 0x911A,
    TIMEOUT_EXPIRED: 0x911B,
    CONDITION_SATISFIED: 0x911C,
    WAIT_FAILED: 0x911D
  };

  function _installConsts(proto, table) {
    for (var k in table) {
      Object.defineProperty(proto, k, {
        value: table[k], writable: false, enumerable: true, configurable: false
      });
    }
  }

  // `canvas`/`drawingBufferWidth`/`drawingBufferHeight` are readonly WebIDL
  // attributes — accessors on the prototype backed by the per-context state,
  // not own data properties of the instance.
  function _installAttrs(proto, names) {
    for (var i = 0; i < names.length; i++) {
      (function(name) {
        Object.defineProperty(proto, name, {
          get: function() { return _glState(this)[name]; },
          enumerable: true, configurable: true
        });
      })(names[i]);
    }
  }

  var _GL_METHODS = {
    // ── State / capability no-ops ──
    enable: function() { _glState(this); },
    disable: function() { _glState(this); },
    blendFunc: function() { _glState(this); },
    depthFunc: function() { _glState(this); },
    pixelStorei: function() { _glState(this); },
    scissor: function() { _glState(this); },
    flush: function() { _glState(this); },
    finish: function() { _glState(this); },
    isContextLost: function() { _glState(this); return false; },
    getError: function() { _glState(this); return 0; },
    getContextAttributes: function() {
      _glState(this);
      // WebGL spec defaults + Chrome's extended dictionary: antialias
      // defaults to TRUE (Lumen wrongly reported false), plus the
      // Chrome-only keys a fingerprint probe enumerates.
      return { alpha: true, antialias: true, depth: true, stencil: false,
               premultipliedAlpha: true, preserveDrawingBuffer: false,
               powerPreference: 'default', failIfMajorPerformanceCaveat: false,
               desynchronized: false, xrCompatible: false };
    },

    viewport: function(x, y, w, h) { _lumen_webgl_viewport(_glState(this).cid, x|0, y|0, w|0, h|0); },
    clearColor: function(r, g, b, a) { _lumen_webgl_clear_color(_glState(this).cid, +r, +g, +b, +a); },
    clear: function(mask) { _lumen_webgl_clear(_glState(this).cid, mask>>>0); },
    clearDepth: function() { _glState(this); },
    clearStencil: function() { _glState(this); },

    // ── Buffers ──
    createVertexArray: function() { return _wrap(_lumen_webgl_create_vertex_array(_glState(this).cid)); },
    bindVertexArray: function(vao) { _lumen_webgl_bind_vertex_array(_glState(this).cid, _unwrap(vao)); },
    deleteVertexArray: function(vao) { _lumen_webgl_delete_vertex_array(_glState(this).cid, _unwrap(vao)); },
    isVertexArray: function(vao) { return _lumen_webgl_is_vertex_array(_glState(this).cid, _unwrap(vao)); },

    createBuffer: function() { return _wrap(_lumen_webgl_create_buffer(_glState(this).cid)); },
    deleteBuffer: function() { _glState(this); },
    bindBuffer: function(target, buffer) {
      _lumen_webgl_bind_buffer(_glState(this).cid, target>>>0, _unwrap(buffer));
    },
    bufferData: function(target, data /*, usage */) {
      var st = _glState(this);
      var arr = [];
      if (data && typeof data.length === 'number') {
        for (var i = 0; i < data.length; i++) arr.push(data[i]);
      } else if (typeof data === 'number') {
        // Size-only allocation: zero-fill.
        for (var j = 0; j < data; j++) arr.push(0);
      }
      if ((target>>>0) === this.ELEMENT_ARRAY_BUFFER) {
        _lumen_webgl_buffer_data_elements(st.cid, target>>>0, arr);
      } else {
        _lumen_webgl_buffer_data(st.cid, target>>>0, arr);
      }
    },
    bufferSubData: function() { _glState(this); },

    // ── Shaders ──
    createShader: function(kind) { return _wrap(_lumen_webgl_create_shader(_glState(this).cid, kind>>>0)); },
    deleteShader: function() { _glState(this); },
    shaderSource: function(shader, src) { _lumen_webgl_shader_source(_glState(this).cid, _unwrap(shader), '' + src); },
    compileShader: function(shader) { _lumen_webgl_compile_shader(_glState(this).cid, _unwrap(shader)); },
    getShaderParameter: function(shader, pname) {
      var st = _glState(this);
      if (pname === this.COMPILE_STATUS) return _lumen_webgl_shader_compiled(st.cid, _unwrap(shader));
      return null;
    },
    getShaderInfoLog: function() { _glState(this); return ''; },

    // ── Programs ──
    createProgram: function() { return _wrap(_lumen_webgl_create_program(_glState(this).cid)); },
    deleteProgram: function() { _glState(this); },
    attachShader: function(program, shader) { _lumen_webgl_attach_shader(_glState(this).cid, _unwrap(program), _unwrap(shader)); },
    detachShader: function() { _glState(this); },
    linkProgram: function(program) { _lumen_webgl_link_program(_glState(this).cid, _unwrap(program)); },
    getProgramParameter: function(program, pname) {
      var st = _glState(this);
      if (pname === this.LINK_STATUS) return _lumen_webgl_program_linked(st.cid, _unwrap(program));
      if (pname === this.VALIDATE_STATUS) return true;
      return null;
    },
    getProgramInfoLog: function() { _glState(this); return ''; },
    validateProgram: function() { _glState(this); },
    useProgram: function(program) { _lumen_webgl_use_program(_glState(this).cid, _unwrap(program)); },

    // ── Attributes / uniforms ──
    getAttribLocation: function(program, name) { return _lumen_webgl_attrib_location(_glState(this).cid, _unwrap(program), '' + name); },
    bindAttribLocation: function() { _glState(this); },
    getUniformLocation: function(program, name) {
      var loc = _lumen_webgl_uniform_location(_glState(this).cid, _unwrap(program), '' + name);
      return loc < 0 ? null : { __loc: loc };
    },
    enableVertexAttribArray: function(index) { _lumen_webgl_enable_attrib(_glState(this).cid, index>>>0); },
    disableVertexAttribArray: function(index) { _lumen_webgl_disable_attrib(_glState(this).cid, index>>>0); },
    vertexAttribPointer: function(index, size, type, normalized, stride, offset) {
      _lumen_webgl_attrib_pointer(_glState(this).cid, index>>>0, size|0, stride|0, offset|0);
    },
    uniform4f: function(location, x, y, z, w) { _lumen_webgl_uniform4f(_glState(this).cid, _locVal(location), +x, +y, +z, +w); },
    uniform4fv: function(location, v) { _lumen_webgl_uniform4f(_glState(this).cid, _locVal(location), +v[0], +v[1], +v[2], +v[3]); },
    uniform3f: function(location, x, y, z) { _lumen_webgl_uniform3f(_glState(this).cid, _locVal(location), +x, +y, +z); },
    uniform3fv: function(location, v) { _lumen_webgl_uniform3f(_glState(this).cid, _locVal(location), +v[0], +v[1], +v[2]); },
    uniform2f: function(location, x, y) { _lumen_webgl_uniform2f(_glState(this).cid, _locVal(location), +x, +y); },
    uniform2fv: function(location, v) { _lumen_webgl_uniform2f(_glState(this).cid, _locVal(location), +v[0], +v[1]); },
    uniform1f: function(location, x) { _lumen_webgl_uniform1f(_glState(this).cid, _locVal(location), +x); },
    uniform1fv: function(location, v) { _lumen_webgl_uniform1f(_glState(this).cid, _locVal(location), +v[0]); },
    uniform1i: function(location, v) { _lumen_webgl_uniform1i(_glState(this).cid, _locVal(location), v|0); },
    uniform1iv: function(location, v) { _lumen_webgl_uniform1i(_glState(this).cid, _locVal(location), (v[0])|0); },
    uniformMatrix4fv: function(location, transpose, data) {
      var arr = [];
      for (var mi = 0; mi < 16; mi++) arr.push(+(data[mi] || 0));
      _lumen_webgl_uniform_mat4fv(_glState(this).cid, _locVal(location), arr);
    },
    uniformMatrix3fv: function(location, transpose, data) {
      var arr = [];
      for (var mi = 0; mi < 9; mi++) arr.push(+(data[mi] || 0));
      _lumen_webgl_uniform_mat3fv(_glState(this).cid, _locVal(location), arr);
    },

    // ── Draw ──
    // mat2 is not tracked by the rasterizer: accepted, does nothing (like the
    // other unimplemented GL calls of this shim), but it must exist.
    uniformMatrix2fv: function() { _glState(this); },
    compressedTexImage2D: function() { _glState(this); },
    compressedTexSubImage2D: function() { _glState(this); },
    drawArrays: function(mode, first, count) { _lumen_webgl_draw_arrays(_glState(this).cid, mode>>>0, first|0, count|0); },
    drawElements: function(mode, count, type, offset) {
      _lumen_webgl_draw_elements(_glState(this).cid, mode>>>0, count|0, type>>>0, offset|0);
    },

    // ── Readback (WebGL: bottom-left origin) ──
    readPixels: function(x, y, width, height, format, type, pixels) {
      var st = _glState(this);
      if (!pixels || typeof pixels.length !== 'number') return;
      var fb = _lumen_webgl_read_pixels(st.cid);
      var dims = _lumen_webgl_dims(st.cid);
      var fw = dims[0], fh = dims[1];
      x = x|0; y = y|0; width = width|0; height = height|0;
      for (var row = 0; row < height; row++) {
        // Flip: WebGL row 0 is the bottom of the framebuffer.
        var srcY = fh - 1 - (y + row);
        for (var col = 0; col < width; col++) {
          var srcX = x + col;
          var di = (row * width + col) * 4;
          if (srcX < 0 || srcX >= fw || srcY < 0 || srcY >= fh) {
            pixels[di] = 0; pixels[di+1] = 0; pixels[di+2] = 0; pixels[di+3] = 0;
            continue;
          }
          var si = (srcY * fw + srcX) * 4;
          pixels[di]   = fb[si];
          pixels[di+1] = fb[si+1];
          pixels[di+2] = fb[si+2];
          pixels[di+3] = fb[si+3];
        }
      }
    },

    // ── Parameters (fingerprint-normalized, ADR-007 Layer 4) ──
    // Chrome splits the pair: VENDOR/RENDERER are the masked WebKit strings,
    // UNMASKED_* (behind WEBGL_debug_renderer_info) carry the real ANGLE
    // adapter description. Returning the same value for both is a tell.
    getParameter: function(pname) {
      var st = _glState(this);
      switch (pname) {
        case this.VENDOR: return 'WebKit';
        case this.RENDERER: return 'WebKit WebGL';
        case this.UNMASKED_VENDOR_WEBGL: return _vendor;
        case this.UNMASKED_RENDERER_WEBGL: return _renderer;
        case this.VERSION: return st.isWebgl2 ? 'WebGL 2.0' : 'WebGL 1.0';
        case this.SHADING_LANGUAGE_VERSION:
          return st.isWebgl2 ? 'WebGL GLSL ES 3.00' : 'WebGL GLSL ES 1.0';
        // Limits reported by a stock Chrome/ANGLE D3D11 backend — the values
        // anti-bot probes compare against a real desktop GPU profile.
        case this.MAX_TEXTURE_SIZE: return 16384;
        case this.MAX_CUBE_MAP_TEXTURE_SIZE: return 16384;
        case this.MAX_RENDERBUFFER_SIZE: return 16384;
        case this.MAX_VIEWPORT_DIMS: return [32767, 32767];
        case this.MAX_VERTEX_ATTRIBS: return 16;
        case this.MAX_VERTEX_UNIFORM_VECTORS: return 4096;
        case this.MAX_VARYING_VECTORS: return 30;
        case this.MAX_FRAGMENT_UNIFORM_VECTORS: return 1024;
        case this.MAX_COMBINED_TEXTURE_IMAGE_UNITS: return 32;
        case this.MAX_VERTEX_TEXTURE_IMAGE_UNITS: return 16;
        case this.MAX_TEXTURE_IMAGE_UNITS: return 16;
        case this.MAX_SAMPLES: return 4;
        case this.ALIASED_LINE_WIDTH_RANGE: return new Float32Array([1, 1]);
        case this.ALIASED_POINT_SIZE_RANGE: return new Float32Array([1, 1024]);
        case this.RED_BITS: return 8;
        case this.GREEN_BITS: return 8;
        case this.BLUE_BITS: return 8;
        case this.ALPHA_BITS: return 8;
        case this.DEPTH_BITS: return 24;
        case this.STENCIL_BITS: return 0;
        case this.SUBPIXEL_BITS: return 4;
        case this.SAMPLES: return 0;
        case this.SAMPLE_BUFFERS: return 0;
        default: return null;
      }
    },
    getExtension: function(name) {
      var st = _glState(this);
      if (name === 'WEBGL_debug_renderer_info') {
        return { UNMASKED_VENDOR_WEBGL: 0x9245, UNMASKED_RENDERER_WEBGL: 0x9246 };
      }
      if (name === 'WEBGL_lose_context') {
        return { loseContext: function() { _lumen_webgl_destroy(st.cid); }, restoreContext: function() {} };
      }
      // ANGLE exposes the rest as inert handles; scripts feature-detect on
      // presence, and a null here reads as "no extensions at all".
      return { __lumen_gl_ext: name };
    },
    getSupportedExtensions: function() {
      _glState(this);
      return ['ANGLE_instanced_arrays', 'EXT_blend_minmax', 'EXT_color_buffer_half_float',
        'EXT_disjoint_timer_query', 'EXT_float_blend', 'EXT_frag_depth',
        'EXT_shader_texture_lod', 'EXT_texture_compression_bptc',
        'EXT_texture_compression_rgtc', 'EXT_texture_filter_anisotropic', 'EXT_sRGB',
        'KHR_parallel_shader_compile', 'OES_element_index_uint', 'OES_fbo_render_mipmap',
        'OES_standard_derivatives', 'OES_texture_float', 'OES_texture_float_linear',
        'OES_texture_half_float', 'OES_texture_half_float_linear',
        'OES_vertex_array_object', 'WEBGL_color_buffer_float',
        'WEBGL_compressed_texture_astc', 'WEBGL_compressed_texture_etc',
        'WEBGL_compressed_texture_etc1', 'WEBGL_compressed_texture_pvrtc',
        'WEBGL_compressed_texture_s3tc', 'WEBGL_compressed_texture_s3tc_srgb',
        'WEBGL_debug_renderer_info', 'WEBGL_debug_shaders', 'WEBGL_depth_texture',
        'WEBGL_draw_buffers', 'WEBGL_lose_context', 'WEBGL_multi_draw',
        'WEBGL_polygon_mode'];
    },

    // ── Textures ──────────────────────────────────────────────────────────
    createTexture: function() { var st = _glState(this); return _wrap(st.nextTexId++); },
    deleteTexture: function() { _glState(this); },
    bindTexture: function(target, tex) {
      var st = _glState(this);
      var tid = _unwrap(tex);
      if ((target>>>0) === 0x0DE1) st.boundTex2D = tid; // GL_TEXTURE_2D
      _lumen_webgl_bind_texture(st.cid, target>>>0, tid);
    },
    activeTexture: function(unit) { _lumen_webgl_active_texture(_glState(this).cid, unit>>>0); },
    texParameteri: function() { _glState(this); },
    generateMipmap: function() { _glState(this); },
    texImage2D: function(target, level, internalformat, width, height, border, format, type, pixels) {
      var st = _glState(this);
      if (arguments.length === 6) {
        // TexImageSource overload: a source that is not an object with numeric
        // dimensions fails WebIDL conversion (getter exceptions propagate).
        var src = arguments[5];
        if (src === null || (typeof src !== 'object' && typeof src !== 'function')
            || typeof src.width !== 'number' || typeof src.height !== 'number') {
          throw new TypeError("Failed to execute 'texImage2D' on 'WebGLRenderingContext': "
            + 'The provided value is not of type TexImageSource.');
        }
        return;
      }
      if (pixels == null || st.boundTex2D === 0) return;
      var w = width|0, h = height|0;
      var arr = [];
      if (pixels && typeof pixels.length === 'number') {
        var expected = w * h * 4;
        for (var pi = 0; pi < expected && pi < pixels.length; pi++) arr.push(pixels[pi] & 0xFF);
      }
      _lumen_webgl_tex_image_2d(st.cid, st.boundTex2D, w, h, arr);
    }
  };

  for (var _mn in _GL_METHODS) {
    _GL1.prototype[_mn] = _GL_METHODS[_mn];
    _GL2.prototype[_mn] = _GL_METHODS[_mn];
  }
  _installConsts(_GL1.prototype, _GL_CONSTS);
  _installConsts(_GL2.prototype, _GL_CONSTS);
  _installConsts(_GL2.prototype, _GL2_CONSTS);
  _installAttrs(_GL1.prototype, ['canvas', 'drawingBufferWidth', 'drawingBufferHeight']);
  _installAttrs(_GL2.prototype, ['canvas', 'drawingBufferWidth', 'drawingBufferHeight']);

  function _makeContext(cid, isWebgl2) {
    var gl = Object.create(isWebgl2 ? _GL2.prototype : _GL1.prototype);
    _glStates.set(gl, {
      cid: cid,
      isWebgl2: isWebgl2,
      boundTex2D: 0,
      nextTexId: 1,
      canvas: null,
      drawingBufferWidth: 0,
      drawingBufferHeight: 0
    });
    return gl;
  }

  function _canvasDims(el) {
    var w = 300, h = 150;
    if (el) {
      if (typeof el.width === 'number' && el.width > 0) w = el.width;
      else if (typeof el.getAttribute === 'function') {
        var aw = parseInt(el.getAttribute('width'), 10);
        if (aw > 0) w = aw;
      }
      if (typeof el.height === 'number' && el.height > 0) h = el.height;
      else if (typeof el.getAttribute === 'function') {
        var ah = parseInt(el.getAttribute('height'), 10);
        if (ah > 0) h = ah;
      }
    }
    return [w, h];
  }

  function _addCanvasStubs(el) {
    var _ctx = null;
    // BUG-348: the element factory (`web_api_shim_mid.js`) has already installed the
    // working '2d'/'bitmaprenderer'/'webgpu' accessor — since BUG-450 on
    // `HTMLCanvasElement.prototype` rather than on every element — and this wrapper
    // adds the WebGL context types ON TOP of it. Returning null for everything else
    // used to shadow that accessor permanently — Canvas 2D was dead for every canvas
    // built with `document.createElement`.
    var _origGetContext = (typeof el.getContext === 'function') ? el.getContext : null;
    el.getContext = function(contextType) {
      // BUG-450: the same argument contract as the prototype method this shadows —
      // §4.12.5 matches `contextId` by exact value, so `'WebGL'` must answer null
      // instead of being lower-cased into a context, and a missing required
      // DOMString is a TypeError. `arguments` is forwarded below, so the two
      // implementations cannot disagree about how many were passed.
      if (arguments.length === 0) {
        throw new TypeError("Failed to execute 'getContext' on 'HTMLCanvasElement': "
          + '1 argument required, but only 0 present.');
      }
      var t = String(contextType);
      if (t === 'webgl' || t === 'webgl2' || t === 'experimental-webgl') {
        if (!_ctx) {
          var d = _canvasDims(el);
          var nid = (el.__nid__ === undefined) ? -1 : el.__nid__;
          var cid = _lumen_webgl_create(nid, d[0], d[1]);
          _ctx = _makeContext(cid, t === 'webgl2');
          var _gst = _glStates.get(_ctx);
          _gst.canvas = el;
          _gst.drawingBufferWidth = d[0];
          _gst.drawingBufferHeight = d[1];
        }
        return _ctx;
      }
      // HTML LS §4.12.4: a canvas carries at most one context. Once WebGL has been
      // handed out for this element, every other type answers null instead of
      // falling through to the factory's '2d'/'bitmaprenderer'/'webgpu' branches.
      if (_ctx) return null;
      return _origGetContext ? _origGetContext.apply(this || el, arguments) : null;
    };
    // Blank data URL — prevents canvas pixel-hash fingerprinting (ADR-007). Installed
    // only as a fallback: the element factory's own toDataURL already returns a blank
    // 1×1 PNG, a valid image where 'data:,' is not, and must not be clobbered either.
    if (typeof el.toDataURL !== 'function') {
      el.toDataURL = function() { return 'data:,'; };
    }
    if (typeof el.toBlob !== 'function') {
      el.toBlob = function(cb) { if (typeof cb === 'function') cb(null); };
    }
  }

  // Forwards every argument (not just `tag`) — GAP-CEREG срез 2 (BUG-890)
  // added a second `options` parameter (`{customElements: registry}`) to the
  // native `createElement`; an arity-1 wrapper here would silently drop it.
  if (typeof document !== 'undefined' && typeof document.createElement === 'function') {
    var _origCreate = document.createElement.bind(document);
    document.createElement = function(tag, options) {
      var el = _origCreate(tag, options);
      if (typeof tag === 'string' && tag.toLowerCase() === 'canvas') {
        _addCanvasStubs(el);
      }
      return el;
    };
  }

  // Срез 6 (ph3-webgl2.md): a <canvas> that came straight from the parsed
  // HTML source never goes through `document.createElement` above, so
  // without this pass its `getContext('webgl'|'webgl2')` would fall through
  // to the DOM-core prototype method (`web_api_shim_mid.js`'s
  // `HTMLCanvasElement.prototype.getContext`, which only wires up
  // '2d'/'bitmaprenderer'/'webgpu') and return null — the WebGL path only
  // ever worked for JS-constructed canvases. `install_webgl_canvas_v8` runs
  // after the DOM-core shim has already built `document` from the parsed
  // tree, so every canvas already in the page exists as a real element here.
  if (typeof document !== 'undefined' && typeof document.getElementsByTagName === 'function') {
    var _existingCanvases = document.getElementsByTagName('canvas');
    for (var _eci = 0; _eci < _existingCanvases.length; _eci++) {
      _addCanvasStubs(_existingCanvases[_eci]);
    }
  }
})();
"#;

/// V8 port of [`install_webgl_canvas`] (Ph3 V8 migration S8): state
/// (`CONTEXTS`, `NEXT_ID`) is module-level `thread_local!`, not a
/// `V8JsRuntime` field — same pattern as `video_bindings_v8`/
/// `audio_element_v8`. Unlike [`crate::canvas2d::install_canvas2d_bindings_v8`],
/// [`WEBGL_SHIM`] is not part of `dom.rs::WEB_API_SHIM` and must be `eval`'d
/// here explicitly, mirroring `geolocation_v8`/`notifications_bindings_v8`'s
/// use of `rt.eval` to seed globals ahead of a standalone shim string.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_webgl_canvas_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
    fingerprint: &lumen_paint::GpuFingerprint,
) -> lumen_core::JsResult<()> {
    use crate::v8_compat::{into_v8_fn1, into_v8_fn2, into_v8_fn3, into_v8_fn4, into_v8_fn5, into_v8_fn6};
    use lumen_core::ext::JsRuntime as _;

    let vendor = fingerprint.vendor().replace('\\', "\\\\").replace('\'', "\\'");
    let renderer = fingerprint.renderer().replace('\\', "\\\\").replace('\'', "\\'");
    rt.eval(&format!(
        "__lumen_C._LUMEN_GPU_VENDOR = '{vendor}'; __lumen_C._LUMEN_GPU_RENDERER = '{renderer}';"
    ))?;

    rt.register_native(
        "_lumen_webgl_create",
        into_v8_fn3(|nid: i32, w: i32, h: i32| -> u32 {
            let id = NEXT_ID.with(|n| {
                let v = n.get();
                n.set(v + 1);
                v
            });
            let gl = SoftwareWebGl::new(w.max(1) as u32, h.max(1) as u32);
            let nid = if nid < 0 { None } else { Some(nid as u32) };
            CONTEXTS.with(|c| c.borrow_mut().insert(id, WebGlEntry { gl, nid }));
            id
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_destroy",
        into_v8_fn1(|id: u32| {
            CONTEXTS.with(|c| {
                c.borrow_mut().remove(&id);
            });
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_viewport",
        into_v8_fn5(|id: u32, x: i32, y: i32, w: i32, h: i32| {
            with_ctx(id, (), |gl| gl.viewport(x, y, w, h));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_clear_color",
        into_v8_fn5(|id: u32, r: f64, g: f64, b: f64, a: f64| {
            with_ctx(id, (), |gl| gl.clear_color(r as f32, g as f32, b as f32, a as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_clear",
        into_v8_fn2(|id: u32, mask: u32| {
            with_ctx(id, (), |gl| gl.clear(mask));
            present(id);
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_create_vertex_array",
        into_v8_fn1(|id: u32| -> u32 { with_ctx(id, 0, |gl| gl.create_vertex_array()) }),
    )?;
    rt.register_native(
        "_lumen_webgl_bind_vertex_array",
        into_v8_fn2(|id: u32, vao: u32| {
            with_ctx(id, (), |gl| gl.bind_vertex_array(vao));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_delete_vertex_array",
        into_v8_fn2(|id: u32, vao: u32| {
            with_ctx(id, (), |gl| gl.delete_vertex_array(vao));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_is_vertex_array",
        into_v8_fn2(|id: u32, vao: u32| -> bool { with_ctx(id, false, |gl| gl.is_vertex_array(vao)) }),
    )?;
    rt.register_native(
        "_lumen_webgl_create_buffer",
        into_v8_fn1(|id: u32| -> u32 { with_ctx(id, 0, |gl| gl.create_buffer()) }),
    )?;
    rt.register_native(
        "_lumen_webgl_bind_buffer",
        into_v8_fn3(|id: u32, target: u32, buffer: u32| {
            with_ctx(id, (), |gl| gl.bind_buffer(target, buffer));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_buffer_data",
        into_v8_fn3(|id: u32, target: u32, data: Vec<f64>| {
            let floats: Vec<f32> = data.into_iter().map(|v| v as f32).collect();
            with_ctx(id, (), |gl| gl.buffer_data_f32(target, floats));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_buffer_data_elements",
        into_v8_fn3(|id: u32, target: u32, data: Vec<f64>| {
            let indices: Vec<u32> = data.into_iter().map(|v| v.max(0.0) as u32).collect();
            with_ctx(id, (), |gl| gl.buffer_data_elements(target, indices));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_create_shader",
        into_v8_fn2(|id: u32, kind: u32| -> u32 { with_ctx(id, 0, |gl| gl.create_shader(kind)) }),
    )?;
    rt.register_native(
        "_lumen_webgl_shader_source",
        into_v8_fn3(|id: u32, shader: u32, src: String| {
            with_ctx(id, (), |gl| gl.shader_source(shader, src));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_compile_shader",
        into_v8_fn2(|id: u32, shader: u32| {
            with_ctx(id, (), |gl| gl.compile_shader(shader));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_shader_compiled",
        into_v8_fn2(|id: u32, shader: u32| -> bool { with_ctx(id, false, |gl| gl.shader_compiled(shader)) }),
    )?;
    rt.register_native(
        "_lumen_webgl_create_program",
        into_v8_fn1(|id: u32| -> u32 { with_ctx(id, 0, |gl| gl.create_program()) }),
    )?;
    rt.register_native(
        "_lumen_webgl_attach_shader",
        into_v8_fn3(|id: u32, program: u32, shader: u32| {
            with_ctx(id, (), |gl| gl.attach_shader(program, shader));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_link_program",
        into_v8_fn2(|id: u32, program: u32| {
            with_ctx(id, (), |gl| gl.link_program(program));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_program_linked",
        into_v8_fn2(|id: u32, program: u32| -> bool { with_ctx(id, false, |gl| gl.program_linked(program)) }),
    )?;
    rt.register_native(
        "_lumen_webgl_use_program",
        into_v8_fn2(|id: u32, program: u32| {
            with_ctx(id, (), |gl| gl.use_program(program));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_attrib_location",
        into_v8_fn3(|id: u32, program: u32, name: String| -> i32 {
            with_ctx(id, -1, |gl| gl.get_attrib_location(program, &name))
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform_location",
        into_v8_fn3(|id: u32, program: u32, name: String| -> i32 {
            with_ctx(id, -1, |gl| gl.get_uniform_location(program, &name))
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_enable_attrib",
        into_v8_fn2(|id: u32, index: u32| {
            with_ctx(id, (), |gl| gl.enable_vertex_attrib_array(index));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_disable_attrib",
        into_v8_fn2(|id: u32, index: u32| {
            with_ctx(id, (), |gl| gl.disable_vertex_attrib_array(index));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_attrib_pointer",
        into_v8_fn5(|id: u32, index: u32, size: i32, stride: i32, offset: i32| {
            with_ctx(id, (), |gl| {
                gl.vertex_attrib_pointer(
                    index,
                    size.max(0) as usize,
                    stride.max(0) as usize,
                    offset.max(0) as usize,
                );
            });
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform4f",
        into_v8_fn6(|id: u32, loc: i32, x: f64, y: f64, z: f64, w: f64| {
            with_ctx(id, (), |gl| gl.uniform4f(loc, x as f32, y as f32, z as f32, w as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform3f",
        into_v8_fn5(|id: u32, loc: i32, x: f64, y: f64, z: f64| {
            with_ctx(id, (), |gl| gl.uniform3f(loc, x as f32, y as f32, z as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform2f",
        into_v8_fn4(|id: u32, loc: i32, x: f64, y: f64| {
            with_ctx(id, (), |gl| gl.uniform2f(loc, x as f32, y as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform1f",
        into_v8_fn3(|id: u32, loc: i32, x: f64| {
            with_ctx(id, (), |gl| gl.uniform1f(loc, x as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform1i",
        into_v8_fn3(|id: u32, loc: i32, v: i32| {
            with_ctx(id, (), |gl| gl.uniform1i(loc, v));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform_mat4fv",
        into_v8_fn3(|id: u32, loc: i32, data: Vec<f64>| {
            let fs: Vec<f32> = data.into_iter().map(|v| v as f32).collect();
            with_ctx(id, (), |gl| gl.uniform_matrix4fv(loc, &fs));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_uniform_mat3fv",
        into_v8_fn3(|id: u32, loc: i32, data: Vec<f64>| {
            let fs: Vec<f32> = data.into_iter().map(|v| v as f32).collect();
            with_ctx(id, (), |gl| gl.uniform_matrix3fv(loc, &fs));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_active_texture",
        into_v8_fn2(|id: u32, unit: u32| {
            with_ctx(id, (), |gl| gl.active_texture(unit));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_bind_texture",
        into_v8_fn3(|id: u32, target: u32, tex_id: u32| {
            with_ctx(id, (), |gl| gl.bind_texture(target, tex_id));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_tex_image_2d",
        into_v8_fn5(|id: u32, tex_id: u32, w: u32, h: u32, data: Vec<u8>| {
            with_ctx(id, (), |gl| gl.tex_image_2d_rgba(tex_id, w, h, &data));
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_draw_arrays",
        into_v8_fn4(|id: u32, mode: u32, first: i32, count: i32| {
            with_ctx(id, (), |gl| gl.draw_arrays(mode, first, count));
            present(id);
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_draw_elements",
        into_v8_fn5(|id: u32, mode: u32, count: i32, gl_type: u32, offset: i32| {
            with_ctx(id, (), |gl| gl.draw_elements(mode, count, gl_type, offset));
            present(id);
        }),
    )?;
    rt.register_native(
        "_lumen_webgl_read_pixels",
        into_v8_fn1(|id: u32| -> Vec<u8> { with_ctx(id, Vec::new(), |gl| gl.pixels().to_vec()) }),
    )?;
    rt.register_native(
        "_lumen_webgl_dims",
        into_v8_fn1(|id: u32| -> Vec<u32> { with_ctx(id, vec![0, 0], |gl| vec![gl.width(), gl.height()]) }),
    )?;

    rt.eval(WEBGL_SHIM)?;
    Ok(())
}

/// V8 test coverage for the functional WebGL shim (the rquickjs twin was
/// removed in S12b-B21; this module ports its 12 tests to V8 verbatim).
#[cfg(all(test, feature = "v8-backend"))]
mod tests_v8 {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;

    fn fp() -> lumen_paint::GpuFingerprint {
        lumen_paint::GpuFingerprint {
            vendor: "WebKit".to_string(),
            renderer: "Generic GPU".to_string(),
        }
    }

    /// Stand-in for `dom.rs::WEB_API_SHIM`'s element factory: the element it hands
    /// back already carries the non-WebGL `getContext` branches and the blank-PNG
    /// `toDataURL`, which is exactly what [`WEBGL_SHIM`]'s `createElement` wrapper
    /// must preserve (BUG-348).
    fn install_minimal_dom(rt: &V8JsRuntime) {
        rt.eval(
            r#"var document = {
  createElement: function(tag) {
    return { _tag: tag, width: 8, height: 8,
             getAttribute: function(){ return ''; }, setAttribute: function(){},
             getContext: function(t) {
               // Exact-value match, like the real prototype method (BUG-450) —
               // a fixture that lower-cased would teach the wrong contract.
               return (String(t) === '2d') ? { __base_2d: true, canvas: this } : null;
             },
             toDataURL: function(){ return 'data:image/png;base64,BASE'; },
             toBlob: function(cb){ if (typeof cb === 'function') cb('base-blob'); } };
  }
};"#,
        )
        .unwrap();
    }

    fn with_webgl() -> V8JsRuntime {
        let rt = V8JsRuntime::new().unwrap();
        install_minimal_dom(&rt);
        super::install_webgl_canvas_v8(&rt, &fp()).unwrap();
        rt
    }

    fn bool_eval(rt: &V8JsRuntime, expr: &str) -> bool {
        matches!(rt.eval(expr).unwrap(), JsValue::Bool(true))
    }

    #[test]
    fn get_context_returns_functional_object() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
var gl = c.getContext('webgl');
gl !== null && typeof gl.drawArrays === 'function' && typeof gl.createBuffer === 'function'"#,
        );
        assert!(ok);
    }

    /// BUG-348 regression: the WebGL wrapper must hand every non-WebGL
    /// `contextType` back to the accessor installed by the element factory
    /// (`this` preserved — `dom.rs`'s '2d' branch builds the context from it).
    /// It used to return `null` for all of them, killing Canvas 2D outright.
    #[test]
    fn get_context_2d_delegates_to_element_factory() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
var ctx2d = c.getContext('2d');
ctx2d !== null && ctx2d.__base_2d === true && ctx2d.canvas === c"#,
        );
        assert!(ok);
    }

    /// One context per canvas (HTML LS §4.12.4): delegation to the element factory
    /// stops once this canvas has been given a WebGL context.
    #[test]
    fn get_context_2d_is_null_after_webgl() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
c.getContext('webgl');
c.getContext('2d') === null"#,
        );
        assert!(ok);
    }

    /// A `contextType` neither side handles still returns `null` (HTML LS §4.12.4).
    #[test]
    fn get_context_unknown_type_returns_null() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            "document.createElement('canvas').getContext('bogus') === null",
        );
        assert!(ok);
    }

    /// BUG-348 (same clobber, second victim): the element factory's `toDataURL`
    /// already returns a blank 1×1 PNG; the WebGL wrapper must not replace it
    /// with the non-image `'data:,'`.
    #[test]
    fn canvas_privacy_stubs_do_not_clobber_element_factory() {
        let rt = with_webgl();
        let url = rt
            .eval("document.createElement('canvas').toDataURL()")
            .unwrap();
        assert_eq!(url, JsValue::String("data:image/png;base64,BASE".into()));
    }

    #[test]
    fn same_context_returned_on_repeated_calls() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
c.getContext('webgl') === c.getContext('webgl')"#,
        );
        assert!(ok);
    }

    /// Срез 1 (ph3-webgl2.md): `getContext('webgl2')` must not be a fingerprint
    /// stub — `getParameter(VERSION)` reports 'WebGL 2.0' distinctly from the
    /// 'WebGL 1.0' a `webgl` context reports, and the context is functional
    /// (not null / not missing draw methods).
    #[test]
    fn webgl2_context_reports_version_2() {
        let rt = with_webgl();
        let version = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl2');
gl.getParameter(gl.VERSION)"#,
            )
            .unwrap();
        assert_eq!(version, JsValue::String("WebGL 2.0".into()));
    }

    #[test]
    fn webgl1_context_still_reports_version_1() {
        let rt = with_webgl();
        let version = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl');
gl.getParameter(gl.VERSION)"#,
            )
            .unwrap();
        assert_eq!(version, JsValue::String("WebGL 1.0".into()));
    }

    /// WebGL 1.0 contexts must not see WebGL2-only enums (UBO/sync/pixel-buffer
    /// targets) — scripts feature-detect WebGL2 by checking these are defined.
    #[test]
    fn webgl2_only_enums_absent_on_webgl1_context() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl = document.createElement('canvas').getContext('webgl');
gl.UNIFORM_BUFFER === undefined"#,
        );
        assert!(ok);
    }

    #[test]
    fn webgl2_context_exposes_ubo_and_sync_enums() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl = document.createElement('canvas').getContext('webgl2');
gl.UNIFORM_BUFFER === 0x8A11 && gl.RGBA8 === 0x8058
  && gl.SYNC_GPU_COMMANDS_COMPLETE === 0x9117"#,
        );
        assert!(ok);
    }

    /// Срез 4 (ph3-webgl2.md): `#version 300 es` shaders with `in`/`out`
    /// storage qualifiers and a user-named fragment colour output run through
    /// the full compile→link→draw→readback pipeline, not just `clear`.
    #[test]
    fn es3_glsl_shader_pipeline_paints_pixels() {
        let rt = with_webgl();
        let g = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl2');
var vs = gl.createShader(gl.VERTEX_SHADER);
gl.shaderSource(vs, '#version 300 es\nin vec2 a_pos;\nvoid main(){ gl_Position = vec4(a_pos, 0.0, 1.0); }');
gl.compileShader(vs);
var fs = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(fs, '#version 300 es\nprecision mediump float;\nout vec4 outColor;\nvoid main(){ outColor = vec4(0.0, 1.0, 0.0, 1.0); }');
gl.compileShader(fs);
var prog = gl.createProgram();
gl.attachShader(prog, vs); gl.attachShader(prog, fs);
gl.linkProgram(prog); gl.useProgram(prog);
if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error('link');
var buf = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, buf);
var verts = new Float32Array([-1,-1, 1,-1, -1,1, -1,1, 1,-1, 1,1]);
gl.bufferData(gl.ARRAY_BUFFER, verts, gl.STATIC_DRAW);
var loc = gl.getAttribLocation(prog, 'a_pos');
gl.enableVertexAttribArray(loc);
gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
gl.viewport(0, 0, 8, 8);
gl.drawArrays(gl.TRIANGLES, 0, 6);
var px = new Uint8Array(4);
gl.readPixels(4, 4, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[1]"#,
            )
            .unwrap();
        assert_eq!(g, JsValue::Number(255.0));
    }

    /// Срез 6 (ph3-webgl2.md): `gl.TEXTURE_2D`/`gl.TEXTUREn` were missing
    /// from the context object — `bindTexture(gl.TEXTURE_2D, tex)` silently
    /// bound nothing (`gl.TEXTURE_2D === undefined`, coerced to `0` and
    /// compared against the real `0x0DE1`), so `texture()` in a GLSL ES 3.00
    /// fragment shader always sampled the no-texture fallback instead of the
    /// uploaded pixel. Uses only named constants, the way real page code must.
    #[test]
    fn named_texture_constants_reach_texture_sampling() {
        let rt = with_webgl();
        let g = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl2');
var vs = gl.createShader(gl.VERTEX_SHADER);
gl.shaderSource(vs, '#version 300 es\nin vec2 a_pos;\nin vec2 a_uv;\nout vec2 v_uv;\nvoid main(){ v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }');
gl.compileShader(vs);
var fs = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(fs, '#version 300 es\nprecision mediump float;\nin vec2 v_uv;\nuniform sampler2D u_tex;\nout vec4 outColor;\nvoid main(){ outColor = texture(u_tex, v_uv); }');
gl.compileShader(fs);
var prog = gl.createProgram();
gl.attachShader(prog, vs); gl.attachShader(prog, fs);
gl.linkProgram(prog); gl.useProgram(prog);
var buf = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, buf);
gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([
  -1,-1,0,0,  1,-1,1,0,  -1,1,0,1,
  -1,1,0,1,   1,-1,1,0,  1,1,1,1
]), gl.STATIC_DRAW);
var posLoc = gl.getAttribLocation(prog, 'a_pos');
gl.enableVertexAttribArray(posLoc);
gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 16, 0);
var uvLoc = gl.getAttribLocation(prog, 'a_uv');
gl.enableVertexAttribArray(uvLoc);
gl.vertexAttribPointer(uvLoc, 2, gl.FLOAT, false, 16, 8);
var tex = gl.createTexture();
gl.activeTexture(gl.TEXTURE0);
gl.bindTexture(gl.TEXTURE_2D, tex);
gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([0, 255, 255, 255]));
gl.uniform1i(gl.getUniformLocation(prog, 'u_tex'), 0);
gl.viewport(0, 0, 8, 8);
gl.drawArrays(gl.TRIANGLES, 0, 6);
var px = new Uint8Array(4);
gl.readPixels(4, 4, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[0] + ',' + px[1] + ',' + px[2] + ',' + px[3]"#,
            )
            .unwrap();
        assert_eq!(g, JsValue::String("0,255,255,255".into()));
    }

    /// Срез 6 (ph3-webgl2.md): `uniformMatrix3fv` reaches the software
    /// rasterizer (embedded as a padded `mat4`, same trick the GLSL `mat3()`
    /// constructor uses) instead of the previous silent no-op stub. A zero
    /// 3×3 matrix collapses every vertex to clip-space origin, so the
    /// triangles degenerate to zero area and paint nothing — the clear
    /// colour survives, proving the uniform actually reached the vertex
    /// shader's `vec4(...) * u_m` multiply.
    #[test]
    fn uniform_matrix3fv_reaches_vertex_shader() {
        let rt = with_webgl();
        let g = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl2');
gl.viewport(0, 0, 8, 8);
gl.clearColor(1, 0, 0, 1);
gl.clear(gl.COLOR_BUFFER_BIT);
var vs = gl.createShader(gl.VERTEX_SHADER);
gl.shaderSource(vs, '#version 300 es\nin vec2 a_pos;\nuniform mat3 u_m;\nvoid main(){ gl_Position = vec4(a_pos, 0.0, 1.0) * u_m; }');
gl.compileShader(vs);
var fs = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(fs, '#version 300 es\nprecision mediump float;\nout vec4 outColor;\nvoid main(){ outColor = vec4(0.0, 1.0, 0.0, 1.0); }');
gl.compileShader(fs);
var prog = gl.createProgram();
gl.attachShader(prog, vs); gl.attachShader(prog, fs);
gl.linkProgram(prog); gl.useProgram(prog);
var buf = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, buf);
var verts = new Float32Array([-1,-1, 1,-1, -1,1, -1,1, 1,-1, 1,1]);
gl.bufferData(gl.ARRAY_BUFFER, verts, gl.STATIC_DRAW);
var loc = gl.getAttribLocation(prog, 'a_pos');
gl.enableVertexAttribArray(loc);
gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
var uloc = gl.getUniformLocation(prog, 'u_m');
gl.uniformMatrix3fv(uloc, false, new Float32Array([0,0,0, 0,0,0, 0,0,0]));
gl.drawArrays(gl.TRIANGLES, 0, 6);
var px = new Uint8Array(4);
gl.readPixels(4, 4, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[0]"#,
            )
            .unwrap();
        assert_eq!(g, JsValue::Number(255.0));
    }

    /// The context is functional, not a stub — `drawArrays` on a `webgl2`
    /// context reaches the same software rasterizer `webgl` does.
    #[test]
    fn webgl2_context_draws_and_reads_back_pixels() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
c.width = 4; c.height = 4;
var gl = c.getContext('webgl2');
gl.clearColor(1, 0, 0, 1);
gl.clear(gl.COLOR_BUFFER_BIT);
var px = new Uint8Array(4);
gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[0] === 255 && px[1] === 0 && px[2] === 0 && px[3] === 255"#,
        );
        assert!(ok);
    }

    /// BUG-711: the context has a nameable, distinct identity per context type,
    /// and the previously missing WebGL1 methods exist.
    #[test]
    fn context_has_webgl_prototype_identity() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
var g1 = c.getContext('webgl');
var g2 = document.createElement('canvas').getContext('webgl2');
var illegal = false;
try { new WebGLRenderingContext(); } catch (e) { illegal = e instanceof TypeError; }
g1 instanceof WebGLRenderingContext && !(g1 instanceof WebGL2RenderingContext)
  && g2 instanceof WebGL2RenderingContext && !(g2 instanceof WebGLRenderingContext)
  && g1.constructor.name === 'WebGLRenderingContext' && illegal
  && typeof g1.uniformMatrix2fv === 'function'
  && typeof g1.compressedTexImage2D === 'function'
  && typeof g1.compressedTexSubImage2D === 'function'"#,
        );
        assert!(ok);
    }

    /// BUG-711: the 6-argument `texImage2D` overload rejects a non-`TexImageSource`.
    #[test]
    fn tex_image_2d_source_overload_rejects_non_source() {
        let rt = with_webgl();
        let ok = rt.eval(
            r#"var gl = document.createElement('canvas').getContext('webgl');
var threw = false;
try { gl.texImage2D(0, 0, 0, 0, 0, globalThis); } catch (e) { threw = e instanceof TypeError; }
var okSrc = true;
try { gl.texImage2D(0, 0, 0, 0, 0, { width: 1, height: 1 }); } catch (e) { okSrc = false; }
threw && okSrc"#,
            )
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true), "{ok:?}");
    }

    #[test]
    fn fingerprint_vendor_is_normalized() {
        let rt = with_webgl();
        let vendor = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl');
var ext = gl.getExtension('WEBGL_debug_renderer_info');
gl.getParameter(ext.UNMASKED_VENDOR_WEBGL)"#,
            )
            .unwrap();
        assert_eq!(vendor, JsValue::String("WebKit".into()));
    }

    /// Privacy fallback (ADR-007): when the element factory offers no `toDataURL`
    /// of its own, this shim's blank stub is what a page sees — never real pixels.
    /// (With the production factory present its blank 1×1 PNG wins instead — see
    /// `canvas_privacy_stubs_do_not_clobber_element_factory`.)
    #[test]
    fn to_data_url_is_blank_without_element_factory_stub() {
        let rt = V8JsRuntime::new().unwrap();
        install_minimal_dom(&rt);
        rt.eval(
            r#"var _base = document.createElement;
document.createElement = function(tag) {
  var el = _base(tag);
  delete el.toDataURL;
  delete el.toBlob;
  return el;
};"#,
        )
        .unwrap();
        super::install_webgl_canvas_v8(&rt, &fp()).unwrap();
        let url = rt
            .eval("document.createElement('canvas').toDataURL()")
            .unwrap();
        assert_eq!(url, JsValue::String("data:,".into()));
    }

    /// Срез 5 (ph3-webgl2.md): `clear`/`drawArrays` must push the framebuffer
    /// into the page `<canvas>`'s `canvas2d` buffer (what the shell uploads as
    /// `canvas:{nid}`), not just make it readable via `readPixels`.
    #[test]
    fn clear_presents_to_page_canvas() {
        let rt = with_webgl();
        rt.eval(
            r#"var c = document.createElement('canvas');
c.__nid__ = 42;
var gl = c.getContext('webgl');
gl.clearColor(0.0, 0.0, 1.0, 1.0);
gl.clear(gl.COLOR_BUFFER_BIT);"#,
        )
        .unwrap();
        // `flush_canvas_updates` marshals onto the runtime's own thread — the
        // natives above ran there too, so a direct `canvas2d::flush_dirty()`
        // call from this test thread would read an empty, unrelated
        // `thread_local` instance instead (BUG-class: cross-thread `thread_local`).
        let dirty = rt.flush_canvas_updates();
        let (_, w, h, pixels) = dirty
            .into_iter()
            .find(|(nid, ..)| *nid == 42)
            .expect("canvas 42 was presented");
        assert_eq!((w, h), (8, 8));
        assert_eq!(&pixels[0..4], &[0, 0, 255, 255]);
    }

    /// A context created without a backing `<canvas>` node (`__nid__` absent, as
    /// in [`install_minimal_dom`]) must not panic and must not present anywhere.
    #[test]
    fn context_without_nid_does_not_present() {
        let rt = with_webgl();
        rt.eval(
            r#"var gl = document.createElement('canvas').getContext('webgl');
gl.clearColor(0.0, 1.0, 0.0, 1.0);
gl.clear(gl.COLOR_BUFFER_BIT);"#,
        )
        .unwrap();
        assert!(rt.flush_canvas_updates().is_empty());
    }

    #[test]
    fn clear_then_read_pixels_roundtrip() {
        let rt = with_webgl();
        // Clear to opaque red, read back the bottom-left pixel.
        let r = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl');
gl.clearColor(1.0, 0.0, 0.0, 1.0);
gl.clear(gl.COLOR_BUFFER_BIT);
var px = new Uint8Array(4);
gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[0]"#,
            )
            .unwrap();
        assert_eq!(r, JsValue::Number(255.0));
    }

    #[test]
    fn full_draw_pipeline_paints_pixels() {
        let rt = with_webgl();
        // Compile a program, upload a fullscreen quad, draw green, read centre.
        let g = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl');
var vs = gl.createShader(gl.VERTEX_SHADER);
gl.shaderSource(vs, 'void main(){}'); gl.compileShader(vs);
var fs = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(fs, 'void main(){}'); gl.compileShader(fs);
var prog = gl.createProgram();
gl.attachShader(prog, vs); gl.attachShader(prog, fs);
gl.linkProgram(prog); gl.useProgram(prog);
if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error('link');
var buf = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, buf);
var verts = new Float32Array([-1,-1, 1,-1, -1,1, -1,1, 1,-1, 1,1]);
gl.bufferData(gl.ARRAY_BUFFER, verts, gl.STATIC_DRAW);
var loc = gl.getAttribLocation(prog, 'a_pos');
gl.enableVertexAttribArray(loc);
gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
var u = gl.getUniformLocation(prog, 'u_color');
gl.uniform4f(u, 0.0, 1.0, 0.0, 1.0);
gl.viewport(0, 0, 8, 8);
gl.drawArrays(gl.TRIANGLES, 0, 6);
var px = new Uint8Array(4);
gl.readPixels(4, 4, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[1]"#,
            )
            .unwrap();
        assert_eq!(g, JsValue::Number(255.0));
    }

    /// Срез 2 (ph3-webgl2.md): `drawElements` sources vertices through a bound
    /// `ELEMENT_ARRAY_BUFFER` index buffer instead of a contiguous range.
    #[test]
    fn draw_elements_indexed_pipeline_paints_pixels() {
        let rt = with_webgl();
        let g = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl');
var vs = gl.createShader(gl.VERTEX_SHADER);
gl.shaderSource(vs, 'void main(){}'); gl.compileShader(vs);
var fs = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(fs, 'void main(){}'); gl.compileShader(fs);
var prog = gl.createProgram();
gl.attachShader(prog, vs); gl.attachShader(prog, fs);
gl.linkProgram(prog); gl.useProgram(prog);
var buf = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, buf);
// 4 unique vertices; index buffer below assembles the two triangles.
var verts = new Float32Array([-1,-1, 1,-1, -1,1, 1,1]);
gl.bufferData(gl.ARRAY_BUFFER, verts, gl.STATIC_DRAW);
var loc = gl.getAttribLocation(prog, 'a_pos');
gl.enableVertexAttribArray(loc);
gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
var ibuf = gl.createBuffer();
gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ibuf);
var idx = new Uint16Array([0, 1, 2, 2, 1, 3]);
gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, idx, gl.STATIC_DRAW);
var u = gl.getUniformLocation(prog, 'u_color');
gl.uniform4f(u, 0.0, 1.0, 0.0, 1.0);
gl.viewport(0, 0, 8, 8);
gl.drawElements(gl.TRIANGLES, 6, gl.UNSIGNED_SHORT, 0);
var px = new Uint8Array(4);
gl.readPixels(4, 4, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
px[1]"#,
            )
            .unwrap();
        assert_eq!(g, JsValue::Number(255.0));
    }

    /// Срез 3 (ph3-webgl2.md): `createVertexArray`/`bindVertexArray` reach a
    /// real VAO on the software backend, not a fingerprint no-op — switching
    /// to a fresh VAO hides the attribute pointer wired on the default one.
    #[test]
    fn bind_vertex_array_isolates_attrib_state() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
c.width = 4; c.height = 4;
var gl = c.getContext('webgl2');
var buf = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, buf);
gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1,-1, 1,-1, -1,1]), gl.STATIC_DRAW);
gl.enableVertexAttribArray(0);
gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
gl.uniform4f(null, 0.0, 1.0, 0.0, 1.0);

var vao = gl.createVertexArray();
gl.bindVertexArray(vao);
gl.drawArrays(gl.TRIANGLES, 0, 3);
var px1 = new Uint8Array(4);
gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px1);
var emptyOnFreshVao = (px1[3] === 0);

gl.bindVertexArray(null);
gl.drawArrays(gl.TRIANGLES, 0, 3);
var px2 = new Uint8Array(4);
gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px2);
var paintedOnDefaultVao = (px2[1] === 255);

emptyOnFreshVao && paintedOnDefaultVao"#,
        );
        assert!(ok);
    }

    #[test]
    fn is_vertex_array_reflects_create_and_delete() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl = document.createElement('canvas').getContext('webgl2');
var vao = gl.createVertexArray();
var wasArray = gl.isVertexArray(vao);
gl.deleteVertexArray(vao);
var isArrayAfterDelete = gl.isVertexArray(vao);
wasArray === true && isArrayAfterDelete === false"#,
        );
        assert!(ok);
    }

    #[test]
    fn attrib_location_is_nonnegative() {
        let rt = with_webgl();
        let loc = rt
            .eval(
                r#"var gl = document.createElement('canvas').getContext('webgl');
var p = gl.createProgram();
gl.getAttribLocation(p, 'a_pos')"#,
            )
            .unwrap();
        match loc {
            JsValue::Number(n) => assert!(n >= 0.0),
            other => panic!("expected number, got {other:?}"),
        }
    }

    /// The WebGL stubs are attached to `<canvas>` only. The discriminator is the
    /// WebGL context rather than the presence of the method, because this test runs
    /// against `install_minimal_dom`'s stand-in factory, which hands a `getContext`
    /// to every tag; in the real shim `getContext` lives on
    /// `HTMLCanvasElement.prototype` and a `<div>` has none at all (BUG-450).
    #[test]
    fn non_canvas_gets_no_webgl_stub() {
        let rt = with_webgl();
        let stubbed = bool_eval(
            &rt,
            "document.createElement('div').getContext('webgl') !== null",
        );
        assert!(!stubbed);
    }

    #[test]
    fn lose_context_extension_present() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl = document.createElement('canvas').getContext('webgl');
var e = gl.getExtension('WEBGL_lose_context');
e !== null && typeof e.loseContext === 'function'"#,
        );
        assert!(ok);
    }

    /// Срез 6 (ph3-webgl2.md): a `<canvas>` that exists in `document` before
    /// `install_webgl_canvas_v8` runs — as every parser-built canvas does,
    /// since the DOM-core shim builds `document` from the already-parsed tree
    /// first — must still get a functional `getContext('webgl2')`. Before this
    /// slice only `document.createElement('canvas')`-built canvases were
    /// wrapped, so a canvas straight out of the HTML source fell through to
    /// the DOM-core prototype method and got `null`.
    #[test]
    fn preexisting_parser_canvas_gets_webgl_stub() {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(
            r#"var _existing = { _tag: 'canvas', width: 8, height: 8,
  getAttribute: function(){ return ''; }, setAttribute: function(){},
  getContext: function(t) { return (String(t) === '2d') ? { __base_2d: true, canvas: this } : null; },
  toDataURL: function(){ return 'data:image/png;base64,BASE'; },
  toBlob: function(cb){ if (typeof cb === 'function') cb('base-blob'); } };
var document = {
  createElement: function(tag) {
    return { _tag: tag, width: 8, height: 8,
             getAttribute: function(){ return ''; }, setAttribute: function(){},
             getContext: function(t) {
               return (String(t) === '2d') ? { __base_2d: true, canvas: this } : null;
             },
             toDataURL: function(){ return 'data:image/png;base64,BASE'; },
             toBlob: function(cb){ if (typeof cb === 'function') cb('base-blob'); } };
  },
  getElementsByTagName: function(tag) {
    return (String(tag) === 'canvas') ? [_existing] : [];
  }
};"#,
        )
        .unwrap();
        super::install_webgl_canvas_v8(&rt, &fp()).unwrap();
        let ok = bool_eval(&rt, "_existing.getContext('webgl2') !== null");
        assert!(ok);
    }

    // ── BUG-1829: методы и константы живут на прототипах, как в Chrome ──────

    /// `WebGLRenderingContext.prototype.getParameter` — функция, и метод
    /// инстанса делегирует именно ей (`gl.getParameter === proto.getParameter`).
    #[test]
    fn get_parameter_lives_on_prototype() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl = document.createElement('canvas').getContext('webgl');
WebGLRenderingContext.prototype.getParameter === gl.getParameter
  && typeof WebGLRenderingContext.prototype.getParameter === 'function'
  && typeof WebGL2RenderingContext.prototype.getParameter === 'function'"#,
        );
        assert!(ok);
    }

    /// Весь интерфейс — на прототипе: ни одного own-метода у инстанса, а
    /// константы читаются через прототип (`gl.VENDOR === proto.VENDOR`).
    #[test]
    fn context_instance_has_no_own_members() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl = document.createElement('canvas').getContext('webgl');
!gl.hasOwnProperty('getParameter') && !gl.hasOwnProperty('drawArrays')
  && !gl.hasOwnProperty('VENDOR')
  && gl.VENDOR === WebGLRenderingContext.prototype.VENDOR
  && gl instanceof WebGLRenderingContext
  && Object.prototype.toString.call(gl) === '[object WebGLRenderingContext]'"#,
        );
        assert!(ok);
    }

    /// Бренд-чек WebIDL: метод прототипа, вызванный с чужим `this`, бросает
    /// TypeError — как `gl.getParameter.call({})` в Chrome.
    #[test]
    fn prototype_method_rejects_foreign_this() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var threw = false;
try { WebGLRenderingContext.prototype.getParameter.call({}, 0x1F00); }
catch (e) { threw = e instanceof TypeError; }
threw"#,
        );
        assert!(ok);
    }

    /// WebGL2-контекст: свои константы (`UNIFORM_BUFFER`) есть на его
    /// прототипе и отсутствуют на WebGL1 — feature-detect как в Chrome.
    #[test]
    fn webgl2_prototype_has_own_constants() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var gl2 = document.createElement('canvas').getContext('webgl2');
WebGL2RenderingContext.prototype.hasOwnProperty('UNIFORM_BUFFER')
  && !WebGLRenderingContext.prototype.hasOwnProperty('UNIFORM_BUFFER')
  && gl2.UNIFORM_BUFFER === WebGL2RenderingContext.prototype.UNIFORM_BUFFER
  && gl2.getParameter(gl2.VERSION) === 'WebGL 2.0'"#,
        );
        assert!(ok);
    }

    /// `canvas`/`drawingBufferWidth` — accessor'ы прототипа, не own-свойства.
    #[test]
    fn canvas_attrs_are_prototype_accessors() {
        let rt = with_webgl();
        let ok = bool_eval(
            &rt,
            r#"var c = document.createElement('canvas');
var gl = c.getContext('webgl');
!gl.hasOwnProperty('canvas') && gl.canvas === c
  && gl.drawingBufferWidth === 8 && gl.drawingBufferHeight === 8"#,
        );
        assert!(ok);
    }
}
