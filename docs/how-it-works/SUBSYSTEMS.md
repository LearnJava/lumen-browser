# Lumen Subsystem State

Per-crate scope, implemented features, deferred items, test counts, and behavioral invariants.
Updated with every plan-item commit. For ground truth — `git log --oneline` + `cargo doc -p <crate>` + read `src/lib.rs`.

The Status cell below is a one-line summary; **the per-crate file is authoritative** and the code
above both. When a row and its file disagree, the file wins and the row is the thing to fix.

## Crates

| Crate | Status | File |
|---|---|---|
| lumen-a11y | 🟡 AXTree (ARIA roles + names + states) + platform bridges | [docs/how-it-works/subsystems/a11y.md](subsystems/a11y.md) |
| lumen-core | ✅ ext traits + URL (vendored `url`, LIB-6) + Punycode + ICC + hash | [docs/how-it-works/subsystems/core.md](subsystems/core.md) |
| lumen-dom | ✅ arena DOM + InputType + DocumentMode | [docs/how-it-works/subsystems/dom.md](subsystems/dom.md) |
| lumen-html-parser | ✅ all 23 HTML5 insertion modes + Declarative Shadow DOM | [docs/how-it-works/subsystems/html-parser.md](subsystems/html-parser.md) |
| lumen-css-parser | 🟡 complete CSS3 selector set; per-property status in `docs/state/CSS-SPECS.md` | [docs/how-it-works/subsystems/css-parser.md](subsystems/css-parser.md) |
| lumen-layout | 🟡 block + inline-flow + flex + grid + replaced + cascade | [docs/how-it-works/subsystems/layout.md](subsystems/layout.md) |
| lumen-paint | 🟡 display list + wgpu renderer (femtovg fallback, ADR-017) + deterministic CPU rasterizer | [docs/how-it-works/subsystems/paint.md](subsystems/paint.md) |
| lumen-renderer | 🟡 separate GPU-process renderer: own headless wgpu device, IPC over `lumen-ipc` (GPU sandbox, `docs/tasks/ph3-gpu-process-sandbox.md`) | no own file yet — see [docs/how-it-works/subsystems/paint.md](subsystems/paint.md) |
| lumen-font | 🟡 TTF/OTF + WOFF2 + variable fonts + COLR/CPAL + rustybuzz shaping (LIB-2/LIB-3) | [docs/how-it-works/subsystems/font.md](subsystems/font.md) |
| lumen-encoding | ✅ detector + decoders + Unicode provider + hyphenation | [docs/how-it-works/subsystems/encoding.md](subsystems/encoding.md) |
| lumen-image | ✅ PNG + JPEG + WebP + GIF + AVIF + SVG (resvg, LIB-4) | [docs/how-it-works/subsystems/image.md](subsystems/image.md) |
| lumen-media-demux | ✅ Демуксеры MP4/fMP4, WebM/Matroska, Ogg без FFmpeg: дорожки, кодеки RFC 6381, пакеты с метками времени, перемотка (UX-VIDEO-DEMUX, ADR-035 п.2); не подключён к `crates/js` | [docs/how-it-works/subsystems/media-demux.md](subsystems/media-demux.md) |
| lumen-av1 | ✅ Общий AV1-декодер (rav1d) для AVIF и видео: потоковый `Decoder`, кадры YUV с pts, YUV→RGBA; кадры побитово как у ffmpeg/libdav1d; asm — фичей `av1-asm` (UX-VIDEO-AV1, ADR-035 п.2); не подключён к `<video>` | [docs/how-it-works/subsystems/av1.md](subsystems/av1.md) |
| lumen-media-native | ✅ Собственный `VideoDecoder` «lumen-native»: реестр декодеров кодеков (AV1 → rav1d, Vorbis → lewton; сюда же бэкенды ОС) поверх `lumen-media-demux`, `canPlayType` по реестру; подключён к `<video>` в штатной сборке (UX-VIDEO-NATIVE, ADR-035 п.1) | [docs/how-it-works/subsystems/media-native.md](subsystems/media-native.md) |
| lumen-media-ffmpeg | 🟡 `VideoDecoder`/`VideoDecodeSession` через hand-rolled FFmpeg FFI, feature `ffmpeg` (off by default); не подключён к `crates/js` (GAP-MEDIADECODE, ADR-030) | [docs/how-it-works/subsystems/media-ffmpeg.md](subsystems/media-ffmpeg.md) |
| lumen-js | ✅ V8 (`rusty_v8` 150.1.0) — the only engine since S12b (2026-08-04) | [docs/how-it-works/subsystems/js.md](subsystems/js.md) |
| lumen-storage | ✅ SQLite + IndexedDB + cookies + history + profiles + HTTP cache + 15 further stores | [docs/how-it-works/subsystems/storage.md](subsystems/storage.md) |
| lumen-knowledge | ✅ FTS5 over history + notes + read-later + omnibox integration | [docs/how-it-works/subsystems/knowledge.md](subsystems/knowledge.md) |
| lumen-ipc | ✅ TCP IPC channel (PH1-4) | [docs/how-it-works/subsystems/network.md](subsystems/network.md) |
| lumen-bidi-server | 🟡 WebDriver BiDi WebSocket server, thin `AutomationHandle` front-end | [docs/how-it-works/subsystems/driver.md](subsystems/driver.md) |
| lumen-mcp | 🟡 MCP tool-server binary, thin `AutomationHandle` front-end | [docs/how-it-works/subsystems/driver.md](subsystems/driver.md) |
| lumen-network | ✅ HTTP/1.1 + HTTP/2 + HTTP/3 (QUIC) + TLS + WebSocket + SSE + DoH/DoT + cache + CORS/auth + IPC transport | [docs/how-it-works/subsystems/network.md](subsystems/network.md) |
| lumen-driver | ✅ BrowserSession trait + InProcessSession headless | [docs/how-it-works/subsystems/driver.md](subsystems/driver.md) |
| lumen-shell | 🟡 window + render + event loop | [docs/how-it-works/subsystems/shell.md](subsystems/shell.md) |
| lumen-update-manifest | ✅ signed `latest.json` format + ed25519 verify + `sign_release` CLI (UPD-10) | [docs/how-it-works/subsystems/update-manifest.md](subsystems/update-manifest.md) |
| lumen-devtools | ✅ WebSocket + minimal CDP | [docs/how-it-works/subsystems/devtools.md](subsystems/devtools.md) |
| lumen-bench | ✅ pipeline benchmark | [docs/how-it-works/subsystems/bench.md](subsystems/bench.md) |
| lumen-canvas | ✅ Canvas 2D CPU rasterizer (`CanvasRenderingContext2D` + Path2D + ImageData) | [docs/how-it-works/subsystems/canvas.md](subsystems/canvas.md) |
| lumen-ai | ⬜ crate skeleton only (feature-flagged, not in default bundle) | [docs/how-it-works/subsystems/ai.md](subsystems/ai.md) |
| lumen-chrome | 🟡 build.rs parse-gate + id/action codegen + runtime host + hit-test/hover/dispatch; the default and only chrome renderer since CC-14/CC-15-6 | [docs/how-it-works/subsystems/chrome.md](subsystems/chrome.md) |
| Infrastructure | workspace + test counts + dep policy | [docs/how-it-works/subsystems/infra.md](subsystems/infra.md) |
