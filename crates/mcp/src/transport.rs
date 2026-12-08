//! MCP line transports bridged into `rmcp` (MCP-STD-S6, ADR-038).
//!
//! Протокол теперь принадлежит SDK `rmcp`; этот модуль даёт блочному
//! line-delimited JSON-RPC (stdin/stdout, TCP-сокет, каналы тестов)
//! адаптер [`rmcp::transport::Transport`]: читающий поток std::io живёт на
//! отдельном потоке и гонит распарсенные сообщения в tokio-канал, записи
//! сериализуются обратно в строки. Нестандартный TCP-транспорт и мост
//! `lumen-mcp` остаются документированным escape hatch для скриптов
//! репозитория (бриф §MCP-STD-S6 п.4).

use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

use rmcp::model::ClientJsonRpcMessage;
use rmcp::service::RxJsonRpcMessage;
use rmcp::transport::Transport;
use rmcp::RoleServer;

/// Линейный JSON-RPC транспорт поверх std::io половинок.
///
/// `R` — читатель строк (BufRead), `W` — писатель. Чтение блокирующее и
/// уходит на отдельный std-поток; запись идёт под `Mutex` из async-контекста
/// (сообщения малы, локальный сокет — недоступность записи эквивалентна
/// разрыву, который `close` ниже и завершает).
pub struct LineTransport<R, W> {
    incoming: tokio::sync::mpsc::UnboundedReceiver<RxJsonRpcMessage<RoleServer>>,
    writer: Arc<Mutex<W>>,
    /// Действие при [`Transport::close`]: для TCP — `shutdown(Both)`, чтобы
    /// заблокированный в `read_line` поток чтения проснулся и завершился.
    on_close: Option<Box<dyn Fn() + Send>>,
    _reader: std::marker::PhantomData<R>,
}

/// Приёмник ошибся в токене — как у старого `McpServer::with_token`:
/// `-32001` JSON-RPC ошибкой, соединение живёт до следующей попытки.
const AUTH_ERROR_CODE: i64 = -32001;

/// Гейт `initialize`-токена для TCP-портов (ADR-024 §Access model, DEVX-15).
/// State-машина читателя: до успешного `initialize` с верным `params.token`
/// любой запрос получает `-32001`, уведомления и ответы отбрасываются.
/// `None` — гейт выключен (stdio).
enum AuthGate {
    /// Аутентификация не требуется.
    Open,
    /// Ждём `initialize` с токеном.
    Awaiting,
    /// `initialize` прошёл.
    Authed,
}

/// Конфигурация входного гейта line-транспорта (MCP-STD-S7).
#[derive(Clone)]
pub struct LineGate {
    /// Токен `initialize` (`params.token`); `None` — без токена.
    pub token: Option<String>,
    /// Живое окно: после верного токена требовать согласие пользователя
    /// (диалог chrome); `params.trust` с одноразовым кодом обходит его.
    /// `None` — согласие не спрашивается (stdio, headless, тесты).
    pub consent: Option<ConsentGate>,
}

/// Согласие на управление для TCP-живого окна.
#[derive(Clone)]
pub struct ConsentGate {
    /// Одноразовый код доверия, который окно печатает в stderr рядом с
    /// токеном (`--launch`-мост предъявляет его в `initialize`); общий на
    /// все соединения порта — первый подошедший `initialize` потребляет.
    pub trust: Arc<Mutex<Option<String>>>,
}

/// Слот одноразового кода доверия: `Some` после `take` Consume-on-match.
pub type TrustSlot = Arc<Mutex<Option<String>>>;

impl<R, W> LineTransport<R, W>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    /// Связать std::io половинки в rmcp-транспорт. `gate` — `Some` включает
    /// входной фильтр (токен TCP-портов, согласие живого окна); `None` —
    /// открытый режим (stdio).
    pub fn new(reader: R, writer: W, gate: Option<LineGate>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let writer = Arc::new(Mutex::new(writer));
        let gate_writer = Arc::clone(&writer);
        let spawn = std::thread::Builder::new()
            .name("lumen-mcp-lines".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                let mut state = match gate.as_ref().and_then(|g| g.token.as_ref()) {
                    Some(_) => AuthGate::Awaiting,
                    None => AuthGate::Open,
                };
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if !gate_passes(&mut state, trimmed, gate.as_ref(), &gate_writer) {
                        continue;
                    }
                    // Легаси-совместимость (MCP-STD-S6): rmcp требует от
                    // `initialize` обязательные `protocolVersion`/`capabilities`/
                    // `clientInfo`, а внутри-репозиторные скрипты и старые
                    // клиенты шлют урезанные params (часто только `token`
                    // гейта). Недостающие поля дополняем дефолтами —
                    // спецификационные клиенты не затрагиваются.
                    let normalized = normalize_initialize(trimmed);
                    match serde_json::from_str::<ClientJsonRpcMessage>(&normalized) {
                        Ok(msg) => {
                            if tx.send(msg).is_err() {
                                break;
                            }
                        }
                        // Нераспознанная строка — как: не роняем
                        // соединение, пропускаем (rmcp сам ответит ошибкой
                        // только на валидный JSON-RPC конверт).
                        Err(_) => continue,
                    }
                }
            });
        // Не смогли поднять поток чтения — транскрипт закрывается сам:
        // `tx` уходит вместе с замыканием, `receive()` отвечает `None`.
        if let Err(e) = spawn {
            eprintln!("[mcp] line reader spawn: {e}");
        }
        Self {
            incoming: rx,
            writer,
            on_close: None,
            _reader: std::marker::PhantomData,
        }
    }

}

impl LineTransport<BufReader<io::Stdin>, io::Stdout> {
    /// Транспорт поверх stdio (без токена — процессу доступен только
    /// породивший его канал).
    pub fn stdio() -> Self {
        Self::new(BufReader::new(io::stdin()), io::stdout(), None)
    }
}

impl LineTransport<BufReader<TcpStream>, TcpStream> {
    /// Транспорт поверх принятого TCP-соединения с гейтом токена.
    pub fn tcp(stream: TcpStream, token: Option<String>) -> io::Result<Self> {
        Self::tcp_gated(
            stream,
            LineGate {
                token,
                consent: None,
            },
        )
    }

    /// Транспорт поверх TCP с полным гейтом: токен + согласие живого окна
    /// (MCP-STD-S7, `--mcp-live-port`).
    pub fn tcp_gated(stream: TcpStream, gate: LineGate) -> io::Result<Self> {
        let writer = stream.try_clone()?;
        let shutdown = stream.try_clone()?;
        let mut t = Self::new(BufReader::new(stream), writer, Some(gate));
        t.on_close = Some(Box::new(move || {
            let _ = shutdown.shutdown(std::net::Shutdown::Both);
        }));
        Ok(t)
    }
}

#[cfg(test)]
impl LineTransport<BufReader<ChanReader>, ChanWriter> {
    /// Пара in-memory половин для тестов: серверная половина —
    /// [`LineTransport`] без гейта, клиентская — [`LinePeer`] с `push`/`recv`.
    pub fn pair() -> (Self, LinePeer) {
        let (client_to_server, server_in) = std::sync::mpsc::channel::<String>();
        let (server_out, client_from_server) =
            std::sync::mpsc::channel::<String>();
        let peer = LinePeer {
            push_tx: client_to_server,
            out_rx: client_from_server,
        };
        let transport = Self::new(
            BufReader::new(ChanReader {
                rx: Arc::new(Mutex::new(server_in)),
                buf: Vec::new(),
            }),
            ChanWriter {
                tx: server_out,
                partial: Vec::new(),
            },
            None,
        );

        (transport, peer)
    }
}

/// Обработать одну входящую строку гейтом. `true` — строку можно отдавать
/// rmcp; `false` — поглощена (отброшена или отвечена ошибкой напрямую).
fn gate_passes<W: Write>(
    gate: &mut AuthGate,
    line: &str,
    config: Option<&LineGate>,
    writer: &Arc<Mutex<W>>,
) -> bool {
    let Some(config) = config else {
        return true; // гейта нет — `new` ставит Open, сюда не доходим
    };
    let Some(expected) = config.token.as_deref() else {
        return true; // токен не задан — открытый гейт
    };
    let v: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let is_request = v.get("id").is_some() && !method.is_empty();
    match gate {
        AuthGate::Open => true,
        AuthGate::Authed => true,
        AuthGate::Awaiting => {
            if is_request && method == "initialize" {
                let provided = v
                    .pointer("/params/token")
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                if !lumen_core::auth::tokens_match(expected, provided) {
                    write_gate_error(writer, &v, "Invalid or missing token");
                    return false;
                }
                // MCP-STD-S7: токен верен — живое окно спрашивает согласие,
                // если клиент не предъявил одноразовый код доверия.
                if let Some(consent) = config.consent.as_ref()
                    && !trust_consumed(&consent.trust, &v)
                {
                    let client = v
                        .pointer("/params/clientInfo/name")
                        .and_then(|n| n.as_str())
                        .filter(|n| !n.is_empty())
                        .unwrap_or("MCP-клиент")
                        .to_string();
                    if !crate::consent::request_consent(&client) {
                        write_gate_error(writer, &v, "Control not consented by user");
                        return false;
                    }
                }
                *gate = AuthGate::Authed;
                return true;
            }
            if is_request {
                write_gate_error(
                    writer,
                    &v,
                    "Not authenticated: call `initialize` with a valid token first",
                );
            }
            // Уведомления и ответы до аутентификации молча отбрасываются.
            false
        }
    }
}

/// Одноразовый код доверия (MCP-STD-S7): `params.trust` совпал с кодом,
/// который окно напечатал в stderr, — код потребляется и согласие не
/// спрашивается. Несовпадение/отсутствие кода — обычный диалог.
fn trust_consumed(trust: &TrustSlot, initialize: &serde_json::Value) -> bool {
    let provided = initialize
        .pointer("/params/trust")
        .and_then(|t| t.as_str())
        .unwrap_or("");
    if provided.is_empty() {
        return false;
    }
    let mut slot = trust.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match slot.as_deref() {
        Some(code) if lumen_core::auth::tokens_match(code, provided) => {
            *slot = None;
            true
        }
        _ => false,
    }
}

/// Дополнить `params` запроса `initialize` обязательными по спецификации
/// полями, если их нет. Возвращает исходную строку, когда нормализация не
/// нужна или невозможна.
fn normalize_initialize(line: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(line) else {
        return Cow::Borrowed(line);
    };
    if v.get("method").and_then(|m| m.as_str()) != Some("initialize") {
        return Cow::Borrowed(line);
    }
    if !v.get("params").is_some_and(|p| p.is_object()) {
        v["params"] = serde_json::json!({});
    }
    let Some(params) = v["params"].as_object_mut() else {
        return Cow::Borrowed(line);
    };
    if params.contains_key("protocolVersion") {
        return Cow::Borrowed(line);
    }
    params.insert(
        "protocolVersion".to_string(),
        serde_json::json!("2025-11-25"),
    );
    params
        .entry("capabilities".to_string())
        .or_insert_with(|| serde_json::json!({}));
    params.entry("clientInfo".to_string()).or_insert_with(|| {
        serde_json::json!({ "name": "lumen-legacy-client", "version": "0" })
    });
    match serde_json::to_string(&v) {
        Ok(s) => Cow::Owned(s),
        Err(_) => Cow::Borrowed(line),
    }
}

fn write_gate_error<W: Write>(writer: &Arc<Mutex<W>>, req: &serde_json::Value, msg: &str) {
    let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
    let resp = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": AUTH_ERROR_CODE, "message": msg },
    });
    if let Ok(mut w) = writer.lock() {
        let _ = writeln!(w, "{resp}");
        let _ = w.flush();
    }
}

/// Реализация [`rmcp::transport::Transport`] для [`LineTransport`].
impl<R, W> Transport<RoleServer> for LineTransport<R, W>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    type Error = io::Error;

    fn send(
        &mut self,
        item: rmcp::service::TxJsonRpcMessage<RoleServer>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        // Future обязана быть 'static — захватываем только owned-состояние.
        let writer = Arc::clone(&self.writer);
        async move {
            let line = serde_json::to_string(&item)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            tokio::task::spawn_blocking(move || {
                let mut w = writer.lock().map_err(|e| io::Error::other(e.to_string()))?;
                writeln!(w, "{line}")?;
                w.flush()
            })
            .await
            .map_err(|e| io::Error::other(e.to_string()))?
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        self.incoming.recv().await
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        if let Some(f) = self.on_close.take() {
            f();
        }
        Ok(())
    }
}

// ── Тестовый in-memory транспорт ──────────────────────────────────────────

/// Клиентская половина [`LineTransport::pair`]-подобного канала для тестов:
/// `push` кладёт JSON-строку серверу, `outgoing`/`recv` читают ответы.
#[cfg(test)]
pub struct LinePeer {
    push_tx: std::sync::mpsc::Sender<String>,
    out_rx: std::sync::mpsc::Receiver<String>,
}

#[cfg(test)]
pub(crate) struct ChanReader {
    rx: Arc<Mutex<std::sync::mpsc::Receiver<String>>>,
    /// Хвост последней выданной строки: read_line просит произвольные куски,
    /// отдаём накопленное по мере надобности.
    buf: Vec<u8>,
}

#[cfg(test)]
impl io::Read for ChanReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.buf.is_empty() {
            let rx = self.rx.lock().map_err(|e| io::Error::other(e.to_string()))?;
            match rx.recv() {
                // Строка хранится без '\n' — добавляем разделитель, чтобы
                // BufReader::read_line её увидел.
                Ok(line) => self.buf = format!("{line}\n").into_bytes(),
                Err(_) => return Ok(0),
            }
        }
        let n = self.buf.len().min(buf.len());
        buf[..n].copy_from_slice(&self.buf[..n]);
        self.buf.drain(..n);
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) struct ChanWriter {
    tx: std::sync::mpsc::Sender<String>,
    /// write() может резать строку — склеиваем до '\n'.
    partial: Vec<u8>,
}

#[cfg(test)]
impl Write for ChanWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.partial.extend_from_slice(buf);
        while let Some(pos) = self.partial.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=pos).collect();
            let s = String::from_utf8_lossy(&line).trim_end().to_string();
            if !s.is_empty() {
                let _ = self.tx.send(s);
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
impl LinePeer {
    /// Поставить входящее JSON сообщение.
    pub fn push(&self, json: &str) {
        let _ = self.push_tx.send(json.to_string());
    }

    /// Прочитать одну исходящую строку; `None` по таймауту.
    pub fn recv(&self, timeout: std::time::Duration) -> Option<String> {
        self.out_rx.recv_timeout(timeout).ok()
    }

    /// Слить все накопленные исходящие строки (ждёт затишья 100 мс).
    pub fn outgoing(&self) -> Vec<String> {
        let mut lines = Vec::new();
        while let Some(l) = self.recv(std::time::Duration::from_millis(100)) {
            lines.push(l);
        }
        lines
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;
    use crate::consent::TEST_SERIAL;

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        TEST_SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Живое окно: токен + consent-гейт с известным кодом доверия.
    fn live_gate(trust_code: &str) -> (LineGate, TrustSlot) {
        let trust: TrustSlot = Arc::new(Mutex::new(Some(trust_code.to_string())));
        let gate = LineGate {
            token: Some("tok123".to_string()),
            consent: Some(ConsentGate {
                trust: Arc::clone(&trust),
            }),
        };
        (gate, trust)
    }

    fn init_line(extra: &str) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"token":"tok123"{extra},"clientInfo":{{"name":"agent","version":"0"}}}}}}"#
        )
    }

    fn writer() -> Arc<Mutex<Vec<u8>>> {
        Arc::new(Mutex::new(Vec::new()))
    }

    #[test]
    fn trust_code_bypasses_consent_and_is_consumed() {
        let _g = serial();
        // UI нет: без кода доверия запрос ушёл бы в 60-секундный отказ.
        crate::consent::uninstall_ui();
        let (gate, trust) = live_gate("s3cr3t");
        let mut state = AuthGate::Awaiting;
        let w = writer();
        let line = init_line(r#","trust":"s3cr3t""#);
        assert!(gate_passes(&mut state, &line, Some(&gate), &w));
        assert!(matches!(state, AuthGate::Authed));
        // Код одноразовый — слот пуст.
        assert!(trust.lock().unwrap().is_none());
        // Следующая строка соединения проходит уже без вопросов.
        assert!(gate_passes(&mut state, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#, Some(&gate), &w));
    }

    #[test]
    fn wrong_trust_falls_back_to_consent_dialog() {
        let _g = serial();
        crate::consent::install_ui(Arc::new(|| {}));
        let (gate, trust) = live_gate("s3cr3t");
        // Чужой код не потребляется и не пропускает.
        assert!(trust.lock().unwrap().is_some());
        // Ответчик: первый запрос разрешаем.
        let answerer = std::thread::spawn(|| {
            for _ in 0..200 {
                if let Some(req) = crate::consent::take_pending() {
                    crate::consent::answer(req.id, true);
                    return req.client;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            String::new()
        });
        let mut state = AuthGate::Awaiting;
        let w = writer();
        let line = init_line(r#","trust":"wrong""#);
        assert!(gate_passes(&mut state, &line, Some(&gate), &w));
        assert!(matches!(state, AuthGate::Authed));
        assert_eq!(answerer.join().unwrap(), "agent");
        // Код доверия не тронут — неверный trust его не потребляет.
        assert!(trust.lock().unwrap().is_some());
        crate::consent::uninstall_ui();
    }

    #[test]
    fn denied_consent_rejects_initialize() {
        let _g = serial();
        crate::consent::install_ui(Arc::new(|| {}));
        let (gate, _trust) = live_gate("s3cr3t");
        let answerer = std::thread::spawn(|| {
            for _ in 0..200 {
                if let Some(req) = crate::consent::take_pending() {
                    crate::consent::answer(req.id, false);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let mut state = AuthGate::Awaiting;
        let w = writer();
        let line = init_line("");
        assert!(!gate_passes(&mut state, &line, Some(&gate), &w));
        assert!(matches!(state, AuthGate::Awaiting));
        // Клиенту ушла JSON-RPC ошибка, а не тишина.
        let out = String::from_utf8_lossy(&w.lock().unwrap()).to_string();
        assert!(out.contains("Control not consented"), "{out}");
        answerer.join().unwrap();
        crate::consent::uninstall_ui();
    }

    #[test]
    fn headless_gate_has_no_consent() {
        // serve_tcp без consent (headless, stdio): initialize с токеном
        // проходит без диалога и без trust-кода.
        let gate = LineGate {
            token: Some("tok123".to_string()),
            consent: None,
        };
        let mut state = AuthGate::Awaiting;
        let w = writer();
        let line = init_line("");
        assert!(gate_passes(&mut state, &line, Some(&gate), &w));
        assert!(matches!(state, AuthGate::Authed));
    }
}
