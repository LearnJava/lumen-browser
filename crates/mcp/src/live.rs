//! MCP over TCP against a live shell window (SDC-2).
//!
//! `run_mcp_mode` (in `lumen-shell`) already serves MCP over stdio/TCP for
//! headless AI-agent automation via `InProcessSession`. This module is the
//! live-window counterpart: `lumen --mcp-live-port N <url>` opens a real,
//! visible window and lets each accepted MCP connection drive it through
//! [`lumen_driver::LiveWindowSession`] — so `screenshot`/`eval` (and the rest
//! of the tool/resource surface) execute for real instead of the headless
//! session's `Err`/empty-default fallbacks.

use std::net::TcpListener;
use std::thread;

use lumen_driver::{AutomationHandle, LiveWindowSession};

use crate::transport::{ConsentGate, LineGate, TrustSlot};
use crate::serve_tcp_gated;

/// Метка одноразового кода доверия в stderr рядом с `[mcp] token:` —
/// её читает `lumen-mcp --launch` и предъявляет в `initialize`
/// `params.trust`, чтобы мост не спрашивал согласие (MCP-STD-S7).
pub const TRUST_MARKER: &str = "[mcp] trust: ";

/// Spawn the live-window MCP server on `127.0.0.1:port`. Non-blocking — runs
/// in a background thread, one connection at a time (matches the existing
/// `--mcp-port` debug-transport model: simple, not meant for concurrent agents).
///
/// Prints a fresh per-run token to stderr next to the port line (ADR-024
/// §Access model, DEVX-15) — every connection must authenticate with it via
/// `initialize` before any other method is served. Рядом — одноразовый код
/// доверия (`[mcp] trust:`): внешнее подключение без него вызывает у
/// пользователя chrome-диалог согласия (MCP-STD-S7).
///
/// Returns `Err` if the port is unavailable. Runs until process exit.
pub fn spawn(port: u16, automation: AutomationHandle) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let token = lumen_core::auth::generate_token();
    let trust: TrustSlot = std::sync::Arc::new(std::sync::Mutex::new(Some(
        lumen_core::auth::generate_token(),
    )));
    eprintln!("[mcp] слушает 127.0.0.1:{port} (live window)");
    eprintln!("[mcp] token: {token}");
    if let Ok(guard) = trust.lock()
        && let Some(code) = guard.as_ref()
    {
        eprintln!("{TRUST_MARKER}{code}");
    }
    thread::Builder::new()
        .name("lumen-mcp-live".into())
        .spawn(move || accept_loop(listener, automation, token, trust))?;
    Ok(())
}

/// Accept incoming connections one at a time; each gets its own
/// [`LiveWindowSession`] bound to a clone of the automation handle.
fn accept_loop(
    listener: TcpListener,
    automation: AutomationHandle,
    token: String,
    trust: TrustSlot,
) {
    let gate = LineGate {
        token: Some(token.clone()),
        consent: Some(ConsentGate { trust }),
    };
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let session = LiveWindowSession::new(automation.clone());
                if let Err(e) = serve_tcp_gated(session, stream, gate.clone()) {
                    eprintln!("[mcp] connection error: {e}");
                }
            }
            Err(e) => {
                eprintln!("[mcp] accept error: {e}");
                break;
            }
        }
    }
}
