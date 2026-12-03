# ADR-030: Media codec strategy — FFmpeg via `ffmpeg-next`/`ffmpeg-sys-next`

## Status

Superseded by [ADR-035](ADR-035-media-decoding-without-ffmpeg.md) (user, 2026-10-12): media is decoded without FFmpeg — `rav1d` + OS decoders + the existing Rust audio decoders, on every platform. The `lumen-media-ffmpeg` crate described below stays as an opt-in developer backend (`ffmpeg-video`), never shipped. Original status: Accepted (decision) — implementation blocked, see Consequences

## Date

2026-09-19

## Context

GAP-MEDIADECODE (`docs/state/ROADMAP.md`, `docs/state/BUGS.md` — no filed bug, size `L`): Lumen decodes
exactly one media format, animated GIF (`crates/js/src/video_bindings.rs`
module doc). `<video>`/`<audio>` never play `video/mp4`, `video/webm` or
`video/ogg` — `canPlayType` returns `""` for all three, and resource selection
ends in "dedicated media source failure steps" without the network layer ever
seeing a request. The 2026-09-17 revision confirmed there is no mature
pure-Rust decoder for H.264/VP8/VP9/AV1 in the ecosystem, and that writing one
is not a one-session task — this is squarely ADR-027's "vendored" side: a
codec bitstream is a spec/committee decision, not a Lumen product decision.
The practical vendored option is FFmpeg (libavformat/libavcodec/libswscale),
via Rust bindings.

The user made the strategy call explicitly on 2026-09-19: **FFmpeg целиком**
(the full FFmpeg suite via bindings), accepting the LGPL/GPL licensing
consequence, over the two alternatives offered (container + codec subset via
narrower crates like `dav1d`/`libvpx`; or an out-of-process decoder isolated
by IPC).

## Decision

Adopt **`ffmpeg-next`** (safe Rust wrapper) + **`ffmpeg-sys-next`** (raw FFI,
`bindgen`-generated) as the vendored media-decode dependency, linked against a
prebuilt FFmpeg **shared-dev** distribution (headers + import libs + DLLs,
via `FFMPEG_DIR`) rather than FFmpeg's own `build`/`static` Cargo feature —
the latter compiles FFmpeg from source (autoconf/make, needs a
MSYS2/yasm/nasm toolchain this project doesn't otherwise require) and is the
same class of "hours, tens of GB, separate toolchain decision" cost ADR
GAP-DOCALLDDA's `V8_FROM_SOURCE` revision measured and rejected for the same
reason. A shared-dev distribution (e.g. the Windows builds published under
`GyanD/codexffmpeg`, matched to `ffmpeg-sys-next`'s targeted FFmpeg version)
avoids that cost entirely — no FFmpeg compilation, only linking against
`.lib`/`.dll` FFmpeg already ships prebuilt.

Trait-anchor: a `VideoDecoder`/`MediaDecoder`-shaped trait in
`lumen_core::ext`, mirroring `ImageDecoder` — the FFmpeg-backed implementation
is the only implementation initially, but the trait keeps a future swap
(narrower codec crates, or an out-of-process decoder) a drop-in change, same
principle as every other provisional entry in `docs/plan/tech-stack.md` §5.

## Alternatives considered

| Alternative | Why rejected |
|---|---|
| Container + codec subset (`dav1d`/`libvpx`/`symphonia`, narrower surface) | User's explicit call was "FFmpeg целиком", not a subset; also does not remove the FFI/bindgen toolchain problem described below — `libvpx`-sys and `dav1d`-sys are the same class of C-binding crate |
| Out-of-process decoder (isolated by IPC) | User's explicit call; also defers the same underlying "how do we call a native decoder from Rust" problem rather than resolving it, plus adds an IPC boundary and a process-lifecycle surface `lumen-ipc` doesn't have prior art for at video-frame rates |
| FFmpeg via `build`/`static` Cargo feature (compile FFmpeg from source) | Same shape of cost as `V8_FROM_SOURCE` (GAP-DOCALLDDA, 2026-09-17 revision): a separate heavyweight build toolchain (MSYS2, yasm/nasm, autoconf/make) this project does not otherwise carry, hours of build time. Shared-dev linking avoids it — FFmpeg is already compiled by the distributor |
| A different high-level FFmpeg crate (e.g. `ac-ffmpeg`, direct hand-rolled FFI) | `ffmpeg-next`/`ffmpeg-sys-next` is the most maintained, most widely used FFmpeg binding in the Rust ecosystem (basis for this ADR's default choice); the hand-rolled-FFI direction is exactly what the Consequences section below flags as the likely next step once the `bindgen` blocker is better understood, not a starting point |

## Consequences

- **Positive:** the decision itself is made and recorded — the next session
  does not need to re-litigate "which library" or "build from source vs.
  link prebuilt", only continue past the specific blocker below.
- **Negative — license surface:** FFmpeg's `full_build` distributions carry
  GPL-licensed components (as opposed to a narrower LGPL-only build); the
  user accepted this explicitly. `cargo-deny`'s license audit
  (`docs/plan/tech-stack.md` §Devtools) will need an explicit allow-list entry
  once the dependency actually lands in `Cargo.toml` — not done yet, see below.
- **Negative — un-landed, live toolchain blocker (measured 2026-09-19):**
  `ffmpeg-sys-next` uses `bindgen` to generate FFI struct layouts from FFmpeg's
  C headers at build time. On this project's mandated `x86_64-pc-windows-msvc`
  target, `bindgen`'s generated Rust structs disagree with `sizeof()` as
  measured by the very same `clang` parse for a **set** of FFmpeg structs
  (`AVFormatContext`, `AVFilterContext`, `AVFilterLink`, `AVFilterGraph`,
  `AVBPrint`, `AVOption`, `AVCodecParser`, …) *and* the C standard library's
  `struct tm` — `ffmpeg-sys-next`'s own generated compile-time layout
  assertions fail with `attempt to compute 1usize - Nusize, which would
  overflow`, meaning bindgen's Rust struct came out **smaller** than the C
  struct clang itself measured for the identical parse. Verified this is not
  an FFmpeg-version or header-availability problem (reproduced identically
  against both FFmpeg 9.0.1 and FFmpeg 7.1 shared-dev builds — matching
  `ffmpeg-sys-next 7.1.3`'s targeted major version made no difference), not a
  missing-header problem (`libavcodec/avfft.h`, removed from FFmpeg's own
  distribution since it was deprecated and dropped — a real but separate
  finding, worked around locally by vendoring the header text from the
  `n7.1` FFmpeg tag purely for `bindgen` to parse), and not a missing
  MSVC-environment problem (reproduced identically with `INCLUDE`/`LIB` unset
  and with them populated via `vcvars64.bat` from the installed VS 2026 Build
  Tools). A direct `clang -target x86_64-pc-windows-msvc` parse of a minimal
  `<time.h>` translation unit correctly measures `sizeof(struct tm) == 36`
  (confirmed via `-Xclang -ast-dump`, including the `MaxFieldAlignmentAttr`
  MSVC ABI pragma FFmpeg's headers apply) — so `bindgen`'s own AST→Rust-struct
  translation step, not clang's parse, is where the size is lost. This is
  narrower than "no working path exists": it is a specific, reproducible
  `bindgen`-on-MSVC translation defect, likely related to how `bindgen`
  handles the anonymous unions/bitfields or the `MaxFieldAlignmentAttr` pragma
  present in several of the failing structs.
- **Future — most promising next step:** none of the structs that fail are
  ones the video-decode path needs field-level access to — `AVFormatContext`,
  `AVCodecContext`, `AVFrame`, `AVFilterGraph` etc. are used through
  `ffmpeg-next`'s and FFmpeg's own accessor functions in real code, not by
  reading struct fields directly from Rust. A **hand-written, minimal FFI
  layer** (a handful of `extern "C"` function declarations against the
  already-linked FFmpeg DLLs — `avformat_open_input`, `avcodec_send_packet`,
  `sws_scale`, etc. — with the handful of structs Rust code actually touches
  declared as `#[repr(C)] struct Opaque { _private: [u8; 0] }` behind
  pointers) sidesteps `bindgen`'s struct-layout translation entirely and does
  not carry this defect, at the cost of writing (and maintaining) that FFI
  surface ourselves instead of consuming it whole from `ffmpeg-sys-next`.
  Cheaper alternative worth trying first: pin an older `ffmpeg-sys-next`
  release (pre-7.x) against a matching older FFmpeg shared-dev build, in case
  the defect is a regression introduced by a specific `bindgen`/FFmpeg-header
  version combination rather than inherent to the crate. Neither has been
  attempted yet — this ADR's job is recording the decision and the precise
  blocker, not resolving it.
- **Not done:** no dependency was added to any `Cargo.toml` in this revision —
  `ffmpeg-sys-next` does not compile on this project's target as measured
  above, and landing a dependency that breaks `cargo build --workspace` is
  worse than landing none. `docs/plan/tech-stack.md` §5's provisional
  accelerators table carries this entry with status "blocked", not "adopted".

## Revision 2026-09-19 (P1, срез 2)

Two things landed this revision:

- **`lumen_core::ext::VideoDecoder` / `VideoDecodeSession` trait-anchor**
  (`crates/core/src/ext.rs`), mirroring `ImageDecoder`'s shape (sniff/probe +
  a decode entry point, no field access on the caller side). Compiles clean
  under `cargo clippy -p lumen-core --all-targets -- -D warnings`. Nothing
  implements it yet — same status as `ImageDecoder` itself.
- **The hand-written-FFI path this ADR's Consequences section flagged as
  "most promising next step" is confirmed to work end-to-end**, live-tested
  outside the repo (`D:\Temp\ffmpeg-ffi-poc`, a throwaway single-file crate,
  not committed — working-boundary rule keeps experiments like this out of
  the tracked tree). A hand-rolled `extern "C"` FFI layer — `AVFormatContext`
  declared as `#[repr(C)] struct AVFormatContext { _private: [u8; 0] }`
  (opaque, no `bindgen`, no field access) plus five function declarations
  (`avformat_version`, `avformat_open_input`, `avformat_find_stream_info`,
  `avformat_close_input`, `av_strerror`) — links against the same FFmpeg 7.1
  shared-dev `.lib` files that broke `bindgen` (`avformat.lib`/`avcodec.lib`/
  `avutil.lib`, `D:\ffmpeg-dev\ffmpeg-7.1-full_build-shared\lib`, resolved via
  a two-line `build.rs` with `cargo:rustc-link-lib=dylib=…`, no `bindgen`
  crate in the dependency tree at all) and, at runtime with the matching
  `bin/` DLLs on `PATH`, successfully opened a real `.webm` file end-to-end:
  `avformat_open_input` → `avformat_find_stream_info` (returns `0`, success)
  → `avformat_close_input`, no crash, no layout assertion — because there is
  no compile-time layout assertion to fail when the struct is opaque.

This confirms the blocker is specifically `bindgen`'s AST→Rust-struct
translation, not FFmpeg linking, header availability, or the MSVC target in
general — exactly what the 2026-09-19 first-revision Consequences section
inferred but had not tested directly.

**Not done, still ahead:** the proof above only reaches `avformat_open_input`/
`avformat_find_stream_info` — it does not decode a single video frame. The
decode loop (`avcodec_find_decoder`, `avcodec_alloc_context3`,
`avcodec_parameters_to_context`, `avcodec_open2`, `av_read_frame`,
`avcodec_send_packet`, `avcodec_receive_frame`, `sws_getContext`/`sws_scale`
into RGBA8) needs `AVFrame`/`AVCodecContext`/`AVPacket` declared too. Unlike
`AVFormatContext` (fully opaque, accessed only through accessor functions in
real FFmpeg-consumer code), `AVFrame` in particular is FFmpeg's own public,
directly-field-accessed struct (`data`/`linesize`/`width`/`height`/`format`/
`pts`) — the hand-rolled layer will have to declare those fields itself,
matching FFmpeg's documented ABI order, rather than lean on opacity the way
`AVFormatContext` does. That is real, unstarted work, not a formality — the
next revision should attempt it before writing the real
`crates/media-ffmpeg`-shaped crate and the `VideoDecoder` impl. Status
remains `planned`.

## Revision 2026-09-19 (P1, срез 3)

The decode loop flagged above as "real, unstarted work" is done and proven,
still in the same throwaway scratch crate (`D:\Temp\ffmpeg-ffi-poc`, not
committed — working-boundary rule). `AVFrame`'s public, directly-field-read
struct was hand-transcribed from the installed FFmpeg 7.1 headers
(`D:\ffmpeg-dev\ffmpeg-7.1-full_build-shared\include`, the same distribution
already linked against) rather than guessed: `data: [*mut u8; 8]`,
`linesize: [c_int; 8]`, `extended_data`, `width`, `height`, `nb_samples`,
`format`, matching `libavutil/frame.h`'s field order exactly. Two more
structs needed field-level layout for the same reason — `AVPacket`
(`data`/`size`/`stream_index`, from `libavcodec/packet.h`, FFmpeg's own
public read/write API for these fields) and the leading fields of
`AVFormatContext` (`nb_streams`/`streams`) and `AVStream` (`codecpar`), needed
only to walk `ctx->streams[i]->codecpar` since no accessor function exists
for that pointer. `AVCodecParameters` itself stayed fully opaque — its
pointer is only ever handed to `avcodec_parameters_to_context()`, never
dereferenced by our code. `AVCodecContext` also stayed opaque throughout.

Full pipeline `avformat_open_input` → `av_find_best_stream` (avoids ever
reading `AVCodecParameters` fields, and avoids a manual
`avcodec_find_decoder(codec_id)` call) → `avcodec_alloc_context3` →
`avcodec_parameters_to_context` → `avcodec_open2` → `av_read_frame` →
`avcodec_send_packet`/`avcodec_receive_frame` → `sws_getContext`/`sws_scale`
into `AV_PIX_FMT_RGBA` ran live against two real files from this repo's own
WPT vendor tree: `tests/wpt/css/css-sizing/aspect-ratio/support/2x2-green.webm`
(VP8/9 — decoded 2×2, `sws_scale` output `rgba[0..4] == [0, 127, 0, 255]`,
correctly green, not zeroed memory) and
`tests/wpt/css/css-ui/support/test.mp4` (H.264 — decoded 400×300 cleanly).
Two different codecs through the same opaque-`AVCodecContext` path confirms
the technique generalizes past the one format tested in срез 2. No `bindgen`
in the dependency tree, no layout assertion, no crash, correct pixel data.

**Not done, still ahead:** this is still the scratch PoC, not
`crates/media-ffmpeg`. Landing the real crate needs: the
`ffmpeg-sys-next`-shaped hand-rolled crate added to the workspace (with the
ADR-027 "why this dependency" justification and the `cargo-deny`
GPL-allow-list entry this ADR's Consequences section flagged as pending),
`build.rs` resolving `FFMPEG_DIR` instead of the PoC's hardcoded
`D:\ffmpeg-dev\...` path, seeking (`av_seek_frame`) for `frame_at(secs)`
rather than this revision's "decode the first frame only" loop, error-path
coverage (corrupt input, no video stream, unsupported codec — the PoC only
exercises the success path), and the actual `VideoDecoder`/
`VideoDecodeSession` impl wired to `crates/js/src/video_bindings.rs`'s
resource-selection algorithm. Status remains `planned`.

## Revision 2026-09-19 (P1, срез 4)

Landed the real crate: `crates/engine/media-ffmpeg` (`lumen-media-ffmpeg`),
registered in the workspace `Cargo.toml`. It carries every item срез 3
flagged as "not done" except the `crates/js` wiring:

- **Feature-gated, not a workspace-wide dependency.** The crate compiles
  clean with `cargo check -p lumen-media-ffmpeg` (no feature) and does
  **not** link FFmpeg at all in that mode — `build.rs` only emits
  `cargo:rustc-link-lib`/`-search` when `CARGO_FEATURE_FFMPEG` is set, and
  panics with a pointer to this ADR if the feature is on but `FFMPEG_DIR`
  is missing. `cargo check --workspace` (measured this revision, no
  feature flags passed) succeeds and never touches FFmpeg — the ADR's
  Consequences-section rule ("landing a dependency that breaks `cargo
  build --workspace` is worse than landing none") holds even though the
  crate itself now exists in the tree.
- **In-memory input, not a file path.** `VideoDecoder::open(&self, bytes:
  &[u8])`'s signature never gets a filesystem path — a real
  `HTMLMediaElement` resource is network/Blob bytes. срез 2/3's PoC only
  ever called `avformat_open_input` with a real path; this revision had to
  add a custom `AVIOContext` (`avio_alloc_context` with hand-written
  `read_packet`/`seek` `extern "C" fn` callbacks reading a boxed
  `Vec<u8>`) — verified live in a second scratch-PoC round (same
  `D:\Temp\ffmpeg-ffi-poc`, not committed) before porting into the crate,
  because it is a materially different code path from file-based
  `avformat_open_input` (`AVFMT_FLAG_CUSTOM_IO`, manual `AVIOContext`
  lifetime, `avformat_close_input` deliberately *not* freeing `pb` when
  that flag is set).
- **`AVFrame`'s hand-transcribed layout had a bug, found by this
  revision's live run, not by inspection:** срез 3's `AVFrameHead`
  omitted `sample_aspect_ratio` (an `AVRational`, two `c_int`) between
  `pict_type` and `pts` (`libavutil/frame.h`) — the PoC never read `pts`,
  only `width`/`height`/`format`/`data`/`linesize`, so the gap was
  invisible until this revision's seek support needed `pts` to know when
  the decode loop reached the requested timestamp. Symptom was a
  nonsensical `pts ≈ 2^32` reported by the live PoC before the fix, `pts =
  0.000` (correct, first frame) after adding the missing field. Lesson:
  a hand-transcribed struct is only as trustworthy as the specific fields
  a given revision actually reads and exercises live — untested fields
  past the last one a prior revision needed can still be wrong.
- **Seeking (`av_seek_frame` + `avcodec_flush_buffers`) verified live**
  against `test.mp4`: seeking to 1.0s and decoding forward from there
  (through the custom `AVIOContext`, not a file) landed on a real decoded
  frame at pts≈1.030s (first decodable frame at/after the keyframe `
  AVSEEK_FLAG_BACKWARD` lands on).
- **Tests exercise the real crate, not the scratch PoC**:
  `cargo test -p lumen-media-ffmpeg --features ffmpeg` (needs `FFMPEG_DIR`
  and the matching `bin/` DLLs on `PATH` at runtime) decodes
  `tests/wpt/css/css-sizing/aspect-ratio/support/2x2-green.webm` (asserts
  the same `rgba[0..4] == [0, 127, 0, 255]` srez 3 measured) and
  `tests/wpt/css/css-ui/support/test.mp4` (dimensions + a `frame_at(1.0)`
  seek), both passing live this revision.
- **License note, not a `cargo-deny` entry:** since the FFI is hand-rolled
  (no `ffmpeg-sys-next`/`ffmpeg-next` in `Cargo.lock`), there is no new
  *Rust crate* for `cargo-deny`'s license audit to flag — the GPL/LGPL
  surface this ADR's Consequences section warned about lives in the linked
  FFmpeg DLLs themselves (a runtime/distribution concern), not in the
  dependency graph `cargo-deny` inspects. This is a real distinction from
  what срез 1's Consequences section anticipated ("`cargo-deny` GPL
  allow-list entry... once the dependency actually lands"), not a
  loophole: shipping the actual DLLs still carries the same licensing
  obligation, tracked here rather than in `deny.toml`.

**Not done, still ahead:** the only item срез 3 flagged that this revision
did not do is wiring `FfmpegVideoDecoder` into
`crates/js/src/video_bindings.rs`'s resource-selection algorithm — the
crate today is self-contained and unused by the rest of the workspace.
Also not done: error-path coverage beyond "no decodable video stream" (a
genuinely corrupt/truncated container past the point `avformat_open_input`
accepts it is untested), audio track decoding (the trait-anchor's own doc
comment scopes audio out of this first wiring), and a decision on whether
`frame_at` re-seeking on every call (this revision's approach — no
"decode forward from last position" fast path) is fast enough for
`<video>` playback framerates once wired to a real render loop. Status
remains `planned`.
