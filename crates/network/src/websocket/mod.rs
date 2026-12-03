//! RFC 6455 WebSocket client with optional RFC 7692 permessage-deflate.
//!
//! Entry point: [`WebSocket::connect`] (plain) or [`WebSocket::connect_deflate`] (with compression).

pub(crate) mod deflate;
pub(crate) mod frame;
pub(crate) mod mask;
pub(crate) mod upgrade;

use std::sync::Arc;

use lumen_core::error::Result;
use lumen_core::event::{Event, TabId};
use lumen_core::ext::{CookieProvider, DnsResolver, EventSink, HstsEnforcement, WebSocketSession, WsMessage};
use lumen_core::url::Url;

use crate::{connect, Error, RawStream};
use frame::Opcode;

// ── Scheme helpers ────────────────────────────────────────────────────────────

/// Parse ws:// or wss:// URL into (host_ascii, port, is_tls, path_and_query).
fn require_ws_scheme(url: &Url) -> Result<(String, u16, bool, String)> {
    let is_tls = match url.scheme() {
        "ws"  => false,
        "wss" => true,
        other => return Err(Error::Network(format!("ws: unsupported scheme: {other}"))),
    };
    let host = url
        .host_ascii()
        .map_err(|e| Error::Network(e.to_string()))?;
    if host.is_empty() {
        return Err(Error::Network(format!(
            "ws: empty host in URL: {}",
            url.as_str()
        )));
    }
    let port = url
        .effective_port()
        .ok_or_else(|| Error::Network(format!("ws: no port for URL: {}", url.as_str())))?;
    // BUG-772, Fetch §3.9 «port blocking»: конструктор `WebSocket` обязан
    // отвергнуть заблокированный порт синхронно, ДО попытки TCP-подключения —
    // иначе страница получает возможность обратиться к произвольной локальной
    // службе (telnet/smtp/irc/…), а каждый отказ ещё и стоит полного
    // ОС-таймаута соединения. Здесь, а не в `connect`/`connect_deflate`,
    // потому что обе точки входа проходят через эту функцию.
    if crate::bad_port::is_bad_port(port) {
        return Err(Error::Network(format!("ws: blocked port: {port}")));
    }
    let path = url.path_and_query();
    Ok((host, port, is_tls, path))
}

// ── WebSocket ─────────────────────────────────────────────────────────────────

/// Cookie context of the document that opened the `WebSocket` (BUG-1851):
/// a same-site handshake carries `Cookie` from the document's jar, the way
/// fetch does (WHATWG HTTP-stateful cookies). `SseCookies` (BUG-1222) is the
/// EventSource counterpart.
pub(crate) struct WsCookies {
    pub(crate) jar: Arc<dyn CookieProvider>,
    /// SameSite site-for-cookies of the owning document (registrable domain).
    pub(crate) top_level_site: Option<String>,
    /// BUG-1628 cookie partition key (site of the top-level document).
    pub(crate) partition: Option<String>,
}

/// `Cookie` header(s) for the handshake (BUG-1851): fetch-style SameSite
/// evaluation via [`crate::cookie_site_context`] — a WebSocket is never a
/// top-level navigation, so a cross-site request lands in the conservative
/// `CrossSite` context. Empty vec when no jar or no matching cookies.
fn cookie_headers(
    cookies: Option<&WsCookies>,
    host:    &str,
    path:    &str,
    is_tls:  bool,
) -> Vec<(String, String)> {
    let Some(c) = cookies else { return Vec::new() };
    let site_ctx = crate::cookie_site_context(host, c.top_level_site.as_deref(), false, "GET");
    let val = c.jar.get_for_request_in_context(host, path, is_tls, c.partition.as_deref(), site_ctx);
    if val.is_empty() {
        Vec::new()
    } else {
        vec![("Cookie".to_owned(), val)]
    }
}

/// Open WebSocket connection. Implements [`WebSocketSession`].
pub(crate) struct WebSocket {
    stream:           RawStream,
    url:              Url,
    tab_id:           TabId,
    sink:             Arc<dyn EventSink>,
    /// Accumulator for fragmented data messages (RFC 6455 §5.4).
    frag_buf:         Vec<u8>,
    /// Opcode of the first fragment (Text or Binary).
    frag_op:          Option<Opcode>,
    /// RSV1 of the first fragment — true when the assembled message needs decompression.
    frag_rsv1:        bool,
    closed:           bool,
    /// Server agreed to permessage-deflate during handshake — decompress incoming RSV1 frames.
    deflate_enabled:  bool,
    /// Compress outgoing data frames when deflate is enabled (WebSocket.compress opt-in).
    compress:         bool,
    /// Server-selected sub-protocol (RFC 6455 §4.1 `Sec-WebSocket-Protocol`); empty if none negotiated.
    protocol:         String,
}

impl WebSocket {
    /// Establish a WebSocket connection to `url` (`ws://` or `wss://`).
    ///
    /// Does not negotiate permessage-deflate. Use [`Self::connect_deflate`] for compression.
    /// `protocols` is the client's ordered preference list. `cookies` — the
    /// document's cookie context (`Cookie` header, BUG-1851); `None` sends none.
    pub(crate) fn connect(
        url:       &Url,
        resolver:  &dyn DnsResolver,
        hsts:      Option<&dyn HstsEnforcement>,
        sink:      Arc<dyn EventSink>,
        tab_id:    TabId,
        protocols: &[String],
        cookies:   Option<&WsCookies>,
    ) -> Result<Self> {
        let (host, port, mut is_tls, path) = require_ws_scheme(url)?;

        if !is_tls && let Some(h) = hsts {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if h.is_https_only(&host, now) {
                is_tls = true;
            }
        }

        // No read timeout on the socket itself: once opened, a WebSocket
        // connection is meant to sit idle between messages far longer than any
        // bounded fetch (BUG-307's timeout is for plain request/response
        // `connect()` calls, not long-lived sockets). The opening handshake
        // below is a short-lived HTTP exchange, not the long-lived idle
        // socket — bounded the same way fetch bounds its response read
        // (BUG-935: a server/proxy that accepts the TCP/TLS connection but
        // never answers the Upgrade request otherwise hangs `read_exact`
        // forever on the ordered EngineThread task).
        let conn = connect(&host, port, is_tls, resolver, crate::tls::TlsProfile::Standard, None, None)?;
        let mut stream = conn.into_stream();

        let _ = stream.set_read_timeout(Some(crate::FETCH_READ_TIMEOUT));
        let key = upgrade::generate_key();
        let protocol = upgrade::perform(&mut stream, &host, &path, &key, protocols, &cookie_headers(cookies, &host, &path, is_tls));
        let _ = stream.set_read_timeout(None);
        let protocol = protocol?;

        sink.emit(&Event::WebSocketConnected {
            tab_id,
            url: url.clone(),
        });

        Ok(Self {
            stream,
            url: url.clone(),
            tab_id,
            sink,
            frag_buf:        Vec::new(),
            frag_op:         None,
            frag_rsv1:       false,
            closed:          false,
            deflate_enabled: false,
            compress:        false,
            protocol,
        })
    }

    /// Connect and negotiate `permessage-deflate` (RFC 7692).
    ///
    /// `compress` controls whether outgoing data frames are compressed.
    /// Incoming frames with RSV1=1 are always decompressed when deflate is active.
    /// `protocols` is the client's ordered preference list. `cookies` — the
    /// document's cookie context (`Cookie` header, BUG-1851); `None` sends none.
    #[allow(clippy::too_many_arguments)]  // как у fetch_with_redirect (docs/how-to-work/lint-policy.md §10)
    pub(crate) fn connect_deflate(
        url:       &Url,
        resolver:  &dyn DnsResolver,
        hsts:      Option<&dyn HstsEnforcement>,
        sink:      Arc<dyn EventSink>,
        tab_id:    TabId,
        compress:  bool,
        protocols: &[String],
        cookies:   Option<&WsCookies>,
    ) -> Result<Self> {
        let (host, port, mut is_tls, path) = require_ws_scheme(url)?;

        if !is_tls && let Some(h) = hsts {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if h.is_https_only(&host, now) {
                is_tls = true;
            }
        }

        // No read timeout on the socket itself: once opened, a WebSocket
        // connection is meant to sit idle between messages far longer than any
        // bounded fetch (BUG-307's timeout is for plain request/response
        // `connect()` calls, not long-lived sockets). The opening handshake
        // below is a short-lived HTTP exchange, not the long-lived idle
        // socket — bounded the same way fetch bounds its response read
        // (BUG-935: a server/proxy that accepts the TCP/TLS connection but
        // never answers the Upgrade request otherwise hangs `read_exact`
        // forever on the ordered EngineThread task).
        let conn = connect(&host, port, is_tls, resolver, crate::tls::TlsProfile::Standard, None, None)?;
        let mut stream = conn.into_stream();

        // GAP-WSASYNC срез 4 (BUG-856): honour an `AbortToken` installed by
        // the caller (`HttpClient::connect_cancellable` via `AbortScope`) —
        // same mechanism `do_request` uses for in-flight fetch abort. Without
        // this, a server that accepts the TCP connection and never answers
        // the Upgrade request holds the blocking read below for the full
        // `FETCH_READ_TIMEOUT` (60s) even after JS calls `close()`, because
        // the old `close_requested` flag was only checked *after* this call
        // returned.
        let token = crate::current_abort_token();
        if let Some(t) = &token
            && t.is_aborted()
        {
            return Err(Error::Aborted("ws: handshake aborted".to_string()));
        }
        let watchdog = token
            .as_ref()
            .and_then(|t| stream.try_clone_tcp().map(|sock| crate::AbortWatchdog::spawn(t.clone(), sock)));

        let _ = stream.set_read_timeout(Some(crate::FETCH_READ_TIMEOUT));
        let key = upgrade::generate_key();
        let handshake = upgrade::perform_with_deflate(&mut stream, &host, &path, &key, protocols, &cookie_headers(cookies, &host, &path, is_tls));
        let _ = stream.set_read_timeout(None);

        if let Some(wd) = watchdog {
            wd.stop();
        }
        if let Some(t) = &token
            && t.is_aborted()
        {
            return Err(Error::Aborted("ws: handshake aborted".to_string()));
        }
        let (deflate_enabled, protocol) = handshake?;

        sink.emit(&Event::WebSocketConnected {
            tab_id,
            url: url.clone(),
        });

        Ok(Self {
            stream,
            url: url.clone(),
            tab_id,
            sink,
            frag_buf:        Vec::new(),
            frag_op:         None,
            frag_rsv1:       false,
            closed:          false,
            deflate_enabled,
            compress: compress && deflate_enabled,
            protocol,
        })
    }

    /// Generate a 4-byte masking key (pseudo-random, not crypto-grade).
    fn mask_key() -> [u8; 4] {
        use std::time::{SystemTime, UNIX_EPOCH};
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0xDEAD_BEEFu32);
        seed.wrapping_mul(0x9E37_79B9).to_le_bytes()
    }

    /// Send a frame. `rsv1=true` for permessage-deflate compressed data frames.
    fn send_frame(&mut self, rsv1: bool, opcode: Opcode, payload: &[u8]) -> Result<()> {
        frame::write_frame(&mut self.stream, true, rsv1, opcode, payload, Some(Self::mask_key()))
    }

    /// Send a data frame, compressing if configured.
    fn send_data(&mut self, opcode: Opcode, data: &[u8]) -> Result<()> {
        if self.compress {
            let compressed = deflate::compress_message(data)?;
            self.send_frame(true, opcode, &compressed)
        } else {
            self.send_frame(false, opcode, data)
        }
    }

    /// Read frames, handling control frames inline, until we have a full
    /// application message (RFC 6455 §5.4 fragmentation reassembly).
    fn recv_inner(&mut self) -> Result<WsMessage> {
        loop {
            let fr = frame::read_frame(&mut self.stream)?;
            if let Some(msg) = self.handle_frame(fr)? {
                return Ok(msg);
            }
        }
    }

    /// Like [`Self::recv_inner`], but each individual frame wait respects the
    /// read timeout the caller already set on `self.stream` (see
    /// [`WebSocketSession::recv_timeout`](lumen_core::ext::WebSocketSession::recv_timeout)) —
    /// returns `Ok(None)` the moment a frame wait times out with no full
    /// message assembled yet, instead of blocking indefinitely (BUG-307).
    fn recv_timeout_inner(&mut self) -> Result<Option<WsMessage>> {
        loop {
            let Some(fr) = frame::try_read_frame(&mut self.stream)? else {
                return Ok(None);
            };
            if let Some(msg) = self.handle_frame(fr)? {
                return Ok(Some(msg));
            }
        }
    }

    /// Process one already-read frame: control frames resolve immediately,
    /// data frames either complete a message or extend the in-progress
    /// fragment buffer (`Ok(None)` — caller should read the next frame).
    fn handle_frame(&mut self, fr: frame::Frame) -> Result<Option<WsMessage>> {
        match fr.opcode {
            Opcode::Ping => {
                // RFC 6455 §5.5.2: respond with Pong immediately.
                let payload = fr.payload.clone();
                self.send_frame(false, Opcode::Pong, &payload)?;
                Ok(Some(WsMessage::Ping(fr.payload)))
            }
            Opcode::Pong => Ok(Some(WsMessage::Pong(fr.payload))),
            Opcode::Close => {
                let (code, reason) = frame::parse_close_payload(&fr.payload);
                if !self.closed {
                    let echo = frame::make_close_payload(code.unwrap_or(1000), &reason);
                    let _ = self.send_frame(false, Opcode::Close, &echo);
                    self.closed = true;
                }
                self.sink.emit(&Event::WebSocketClosed {
                    tab_id: self.tab_id,
                    url:    self.url.clone(),
                    code,
                    reason: reason.clone(),
                });
                Ok(Some(WsMessage::Close { code, reason }))
            }
            Opcode::Text | Opcode::Binary => {
                if fr.fin {
                    let payload = self.maybe_decompress(fr.rsv1, fr.payload)?;
                    return self.finish_data(fr.opcode, payload).map(Some);
                }
                // First fragment of a multi-frame message.
                self.frag_op   = Some(fr.opcode);
                self.frag_buf  = fr.payload;
                self.frag_rsv1 = fr.rsv1;
                Ok(None)
            }
            Opcode::Continuation => {
                let Some(op) = self.frag_op else {
                    return Err(Error::Network(
                        "ws: continuation frame without preceding data frame".into(),
                    ));
                };
                self.frag_buf.extend_from_slice(&fr.payload);
                if fr.fin {
                    let buf  = std::mem::take(&mut self.frag_buf);
                    let rsv1 = self.frag_rsv1;
                    self.frag_op   = None;
                    self.frag_rsv1 = false;
                    let payload = self.maybe_decompress(rsv1, buf)?;
                    return self.finish_data(op, payload).map(Some);
                }
                Ok(None)
            }
        }
    }

    /// Decompress `payload` if `rsv1` is set and deflate is enabled.
    fn maybe_decompress(&self, rsv1: bool, payload: Vec<u8>) -> Result<Vec<u8>> {
        if rsv1 && self.deflate_enabled {
            deflate::decompress_message(&payload)
        } else {
            Ok(payload)
        }
    }

    /// Emit the message event and convert raw bytes into a `WsMessage`.
    fn finish_data(&self, opcode: Opcode, payload: Vec<u8>) -> Result<WsMessage> {
        if opcode == Opcode::Text {
            let text = String::from_utf8(payload)
                .map_err(|_| Error::Network("ws: invalid UTF-8 in text message".into()))?;
            self.sink.emit(&Event::WebSocketMessage {
                tab_id:    self.tab_id,
                url:       self.url.clone(),
                is_binary: false,
                len:       text.len(),
            });
            Ok(WsMessage::Text(text))
        } else {
            let len = payload.len();
            self.sink.emit(&Event::WebSocketMessage {
                tab_id:    self.tab_id,
                url:       self.url.clone(),
                is_binary: true,
                len,
            });
            Ok(WsMessage::Binary(payload))
        }
    }
}

impl WebSocketSession for WebSocket {
    fn send_text(&mut self, text: &str) -> Result<()> {
        self.send_data(Opcode::Text, text.as_bytes())
    }

    fn send_binary(&mut self, data: &[u8]) -> Result<()> {
        self.send_data(Opcode::Binary, data)
    }

    fn recv(&mut self) -> Result<WsMessage> {
        self.recv_inner()
    }

    fn recv_timeout(&mut self, timeout: std::time::Duration) -> Result<Option<WsMessage>> {
        // Best-effort: if the platform refuses to set a read timeout, fall
        // back to the (correct, if unbounded) blocking path rather than
        // erroring the whole connection out.
        if self.stream.set_read_timeout(Some(timeout)).is_err() {
            return self.recv_inner().map(Some);
        }
        let result = self.recv_timeout_inner();
        // Restore blocking mode so a plain `recv()` call after this one (or
        // this same session reused via the trait's default `recv`) keeps its
        // original "wait forever" semantics instead of silently inheriting
        // a leftover timeout.
        let _ = self.stream.set_read_timeout(None);
        result
    }

    fn close(&mut self, code: u16, reason: &str) -> Result<()> {
        if !self.closed {
            let payload = frame::make_close_payload(code, reason);
            self.send_frame(false, Opcode::Close, &payload)?;
            self.closed = true;
        }
        Ok(())
    }

    fn protocol(&self) -> &str {
        &self.protocol
    }
}
