# ADR-038: MCP protocol and transport layer on the official Rust SDK (`rmcp`); tool definitions and bodies stay ours

## Status

Accepted

## Date

2026-12-03

## Context

The MCP server ([`crates/mcp`](../../crates/mcp), 4 405 lines across `protocol.rs`, `transport.rs`, `server.rs`, `bridge.rs`, `live.rs`, `main.rs`) speaks JSON-RPC over its own hand-written envelope: `serde`/`serde_json` only, a synchronous read–handle–write loop, its own `initialize` handshake, its own frame codec for stdio and TCP. The directive «привести MCP к стандарту на 100%» (owner, 2026-12-03) starts from an audit against the current protocol revision 2026-07-28: the base conforms (stdio framing, legacy handshake, `isError`, token), and **seven deviations are filed as BUG-1863…BUG-1869** (`resources/read` shape, modern-era `server/discover` and `_meta` versioning, tool annotations and `structuredContent`, tools for screenshots/logs, cancellation and progress, Streamable HTTP, user consent).

The MCP protocol is a committee-owned artifact in the sense of [ADR-027](ADR-027-own-vs-vendored-boundary.md): *«if we implement this ourselves and disagree with the reference, we are wrong by definition»*. Every future revision lands as hand-patched diff on a layer that already deviates in seven places. The official Rust SDK is the `rmcp` crate (modelcontextprotocol/rust-sdk): implements 2026-07-28, transports stdio/child-process/in-process/Streamable HTTP, tools via `#[tool]` macros with schemars-generated schemas, **asynchronous on tokio**.

Two constraints made this decision worth an ADR rather than a line item:

1. **ADR-027's forbidden list names `tokio` (and `hyper`) permanently.** Taking `rmcp` takes tokio — there is no sync mode. A decision that contradicts a standing ADR must scope the boundary explicitly or S2 inherits a citable blocker.
2. The cost was unknown and the brief demanded a spike before committing: cold-build time, dependency list (does `reqwest`/`hyper` duplicate Lumen's own network stack?), and the integration shape for the synchronous `BrowserSession` trait.

Owner decision 2026-12-03: **variant A** — the protocol and transport layer on `rmcp`, tool definitions and bodies stay ours.

## Decision

`crates/mcp` adopts `rmcp` as the protocol and transport layer:

- **The SDK owns:** JSON-RPC envelope, version negotiation and the legacy handshake (both protocol eras), transport plumbing (stdio now, Streamable HTTP in MCP-STD-S6), schema generation for tool arguments (`schemars`), request routing (`#[tool_router]`/`#[tool_handler]`).
- **Lumen owns:** the tool/resource surface — definitions and bodies (`on_tools_list` tool literals, `dispatch_tool` bodies, `read_resource`) re-attached as `#[tool]` handlers over the same `BrowserSession` calls; the token model (ADR-024); `SERVER_INSTRUCTIONS`; the non-standard TCP bridge transport (documented escape hatch for repo scripts, stays outside the SDK).
- **Features:** `default-features = false, features = ["base64", "macros", "server", "transport-io"]`. This keeps `chrono` out (RUSTSEC-2026-0543; `chrono` leaves rmcp's defaults in its next major anyway) and keeps every client-side feature off — `reqwest` never enters the tree.
- **tokio boundary (amendment to ADR-027):** tokio is allowed as *the SDK's required substrate, confined to the MCP automation layer* (`lumen-mcp`, and via `lumen-shell` linked into `lumen.exe`; the runtime is built only when an MCP server actually starts — `--mcp*` flags or bridge attach). The forbidden list of ADR-027 stays intact for the engine: `crates/engine/*`, `lumen-network`, and the shell main loop remain std-only, and no engine crate may depend on `lumen-mcp` or tokio. The criterion is unchanged — rendering, cascade, paint and network decisions stay ours; the MCP wire protocol is committee-owned, and the committee's implementation runs on tokio.

### Spike measurements (2026-12-03, Windows MSVC, rustc 1.97.0, rust-lld, workspace dev profiles mirrored: dependencies `opt-level=3, debug=false`; sccache cold — 3 hits / 64 misses)

| What | Result |
|---|---|
| `rmcp` version | 3.12.1 (released 2026-12-02; **MSRV 1.88** < workspace `rust-version` 1.95) |
| stdio server dependency graph | **84 packages (83 new)**: tokio 1.54, tokio-util, futures, indexmap, jiff, sha2, tracing, schemars 1.2, uuid, base64, proc-macros. **Zero**: hyper, reqwest, tower, chrono |
| cold build, stdio graph | **231 s (~4 min)** |
| Streamable HTTP server transport (for S6) | **+14 packages, +194 s** on top: `http`/`http-body`/`http-body-util`, `sse-stream`, `tokio-stream`, `tower-service` (the trait only), `async-trait`, `rand`. Still **no hyper, no reqwest** — rmcp's server side is a tower `Service`; the socket binding stays ours |
| network-stack duplication | None: `lumen-network` (own sync rustls stack) untouched; reqwest would enter only via client features, which Lumen never enables |
| integration pattern | Proven live: sync `BrowserSession` behind `Arc<Mutex<S>>`, every session call in `tokio::task::spawn_blocking`; probe passed `initialize` (2025-06-18 handshake) → `tools/list` with schemars-generated schemas → `tools/call` `navigate`/`a11y_tree` reaching the session, its errors surfacing as `-32603` |

Reference implementation: `crates/mcp/spike-rmcp` — its own workspace on purpose (not a Lumen workspace member, not built by CI, not production code). API notes recorded there: tool arguments arrive as `Parameters<T>` (`T: Deserialize + JsonSchema`; the schemars derive needs `schemars` as a direct dependency), `get_info` returns `ServerConfig`, non-exhaustive model structs are built through builders. (Scheduling: the note first said the spike is «absorbed by MCP-STD-S2» — see the amendment below; the migration is bound to MCP-STD-S6, the spike stays as reference until then.)

### Migration cost

Of the current 4 405 lines: the envelope (`protocol.rs`), the frame codecs (`transport.rs`), and the request loop with handshake and version negotiation (`server.rs` `run`/`handle_request`/`on_initialize`, ~700 lines) are deleted outright — the SDK replaces them and, per BUG-1863…1869, replaces them *correctly*. The tool and resource bodies (~2 800 lines with tests) keep their logic; they re-attach as `#[tool]` handlers, with `Json<Value>` as the escape hatch so S2 stays minimal instead of rewriting 58 tool schemas at once. No engine crate is touched, so no golden set moves.

### `rmcp` update rule

`rmcp` releases roughly weekly (3.6.0 → 3.12.1 in six weeks). Therefore:

1. Pin the minor (`rmcp = "3.12"`), never float a major, never chase releases.
2. Bump only for: (a) adopting a new protocol revision — each is its own `MCP-STD-V<rev>` roadmap row; (b) a RUSTSEC advisory; (c) a needed feature or fix.
3. Every bump commit runs the conformance harness (MCP-STD-S8 script; until it exists — `cargo test -p lumen-mcp` plus the ZCode live probe) and `cargo hakari generate` (workspace-hack picks up the new tree).
4. Client-side rmcp features stay off permanently; the engine stays tokio-free (guard: no engine/network crate depends on `lumen-mcp`).

## Alternatives considered

| Alternative | Why rejected |
|---|---|
| **Variant B** — keep the own implementation, hold conformance via official-schema validation in tests and the MCP-STD-S8 suite | Rejected by the owner 2026-12-03. It keeps a hand-written protocol layer that already deviates in seven places, and pays every future revision as manual re-derivation — exactly the «wrong by definition» case of ADR-027. The spike shows variant A's price is modest: ~4 min of cold build and 83 crates, none of them engine dependencies |
| Hybrid — `rmcp` transports only, keep the own envelope | Loses the main benefit: the envelope, versioning and handshake are where revisions bite (all seven audit deviations live there). Keeps the deviating code paths and adds a second JSON-RPC vocabulary |
| A generic JSON-RPC crate (`jsonrpsee` etc.) under the own MCP layer | Same as variant B plus a new dependency; none of them knows MCP semantics (`server/discover`, `_meta` versioning, `resultType`, cancellation) |
| `rmcp` with default features | Drags `chrono` (RUSTSEC-2026-0543) and the whole client machinery |

## Consequences

- **Positive:** the seven audit deviations are fixed by construction in S2 rather than patched; a new protocol revision is a crate bump plus a conformance run, not a rewrite of the handshake; tool schemas come from types instead of hand-maintained `json!` literals.
- **Positive:** measured price is bounded: ~4 min cold build, 83 new crates, no hyper/reqwest/chrono, MSRV comfortable (1.88 vs 1.95).
- **Negative:** tokio enters the workspace — the first async runtime, tied to one subsystem. The engine stays std-only by the ADR-027 amendment above; the runtime is created only when an MCP server runs.
- **Negative:** two error vocabularies (`lumen_core::error::Error` → `rmcp::ErrorData` mapping at tool boundaries) and a weekly-release dependency that must be pinned deliberately — hence the update rule.
- **Negative:** `Mutex` on the session serialises tool calls; concurrent requests queue (the live window already accepts one connection at a time — [`live.rs`](../../crates/mcp/src/live.rs) — so nothing regresses; MCP-STD-S5 moves execution off the read loop, which the SDK's model supports).
- **Future:** revisit only if `rmcp` stalls (no release matching a new revision within the two-week MCP-STD-V window) or breaks MSRV/Windows — then variant B returns, with the S8 conformance harness as the safety net it was designed to be.

## Amendment 2026-12-03 (MCP-STD-S2)

The migration did **not** land in S2. The slice brief ([`docs/tasks/MCP-STD.md`](../../tasks/MCP-STD.md) §MCP-STD-S2) scoped S2 as dual-era protocol semantics on the current envelope — `server/discover`, per-request `_meta` versioning, `resultType`, `ttlMs`/`cacheScope`, `-32022`, legacy handshakes with `2025-11-25` added — and explicitly kept the stdio/TCP transports, the bridge and the token flow untouched (modern-transport auth is S6). S2 was implemented exactly so, by hand, on the own layer.

Consequences, correcting the two claims above: the deviations the pre-S6 slices close (S2 → BUG-1864, S3 → BUG-1865, S5 → BUG-1867) are fixed in the own layer by hand, not "by construction"; the envelope deletion from §Migration cost (~700 lines) remains open work, bound to MCP-STD-S6 — that is where variant A enters production ("при варианте A — сервер `rmcp`" per the S6 brief), and the `#[tool]` re-attachment with the `Json<Value>` escape hatch happens then. Until that session the "protocol is not hand-written" rule of the track brief §Актуальность holds only for the future HTTP transport; the own envelope serves stdio/TCP and must follow revisions by hand in the interim — one more reason not to let S6 drift.
