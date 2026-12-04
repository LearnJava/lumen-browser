//! MCP transport layer (stdio, TCP socket, in-memory for tests).

use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;

use crate::protocol::McpMessage;
use lumen_core::error::Result;

/// Абстракция транспорта для MCP сообщений.
pub trait Transport: Send + Sync {
    /// Прочитать одно сообщение (блокирующе).
    fn read_message(&mut self) -> Result<McpMessage>;

    /// Отправить сообщение (блокирующе).
    fn write_message(&mut self, msg: &McpMessage) -> Result<()>;

    /// Разделить транспорт на две половины (MCP-STD-S5): первая используется
    /// только для [`read_message`](Self::read_message), вторая — только для
    /// [`write_message`](Self::write_message), так что чтение и запись могут
    /// жить на разных потоках. Реализации обязаны отдавать независимые
    /// дескрипторы (TCP — клоны сокета, stdio — разные std-дескрипторы).
    fn into_halves(self) -> (Box<dyn Transport>, Box<dyn Transport>)
    where
        Self: Sized + 'static;
}

/// Stdio-транспорт (stdin/stdout).
///
/// Читает JSON-RPC сообщения из stdin (одно на строку),
/// пишет ответы в stdout.
pub struct StdioTransport {
    reader: BufReader<io::Stdin>,
    writer: io::Stdout,
}

impl StdioTransport {
    /// Создать новый stdio-транспорт.
    pub fn new() -> Self {
        Self {
            reader: BufReader::new(io::stdin()),
            writer: io::stdout(),
        }
    }
}

impl Default for StdioTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for StdioTransport {
    fn into_halves(self) -> (Box<dyn Transport>, Box<dyn Transport>) {
        // stdin и stdout — разные дескрипторы: половины не пересекаются.
        (Box::new(Self::new()), Box::new(Self::new()))
    }

    fn read_message(&mut self) -> Result<McpMessage> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Err(lumen_core::error::Error::Other("EOF".into())),
            Ok(_) => Ok(McpMessage::from_json(&line)),
            Err(e) => Err(lumen_core::error::Error::Io(e.to_string())),
        }
    }

    fn write_message(&mut self, msg: &McpMessage) -> Result<()> {
        let json = msg
            .to_json()
            .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
        writeln!(self.writer, "{}", json)
            .map_err(|e| lumen_core::error::Error::Io(e.to_string()))?;
        self.writer
            .flush()
            .map_err(|e| lumen_core::error::Error::Io(e.to_string()))?;
        Ok(())
    }
}

/// TCP-транспорт для `--mcp-port N` режима.
///
/// Обслуживает одно соединение на заданном сокете (line-delimited JSON-RPC).
pub struct TcpTransport {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl TcpTransport {
    /// Создать транспорт поверх уже принятого `TcpStream`.
    pub fn from_stream(stream: TcpStream) -> io::Result<Self> {
        let writer = stream.try_clone()?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
        })
    }
}

impl Transport for TcpTransport {
    fn into_halves(self) -> (Box<dyn Transport>, Box<dyn Transport>) {
        // TCP — полный дуплекс: клоны одного сокета дают независимые
        // дескрипторы. Читающая половина сохраняет исходный BufReader (в нём
        // может быть буфер уже пришедших байт), пишущая — исходный writer.
        // Вызывается в начале `run()`, до первого чтения, так что буфер пуст.
        match (self.writer.try_clone(), self.writer.try_clone()) {
            (Ok(write_dummy), Ok(read_sock)) => {
                let read_half = TcpTransport { reader: self.reader, writer: write_dummy };
                let write_half =
                    TcpTransport { reader: BufReader::new(read_sock), writer: self.writer };
                (Box::new(read_half), Box::new(write_half))
            }
            // Клонирование сокета не удалось (исчерпание дескрипторов ОС):
            // чтение продолжает работать, запись деградирует в ошибку.
            _ => (Box::new(self), Box::new(DeadTransport)),
        }
    }

    fn read_message(&mut self) -> Result<McpMessage> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Err(lumen_core::error::Error::Other("EOF".into())),
            Ok(_) => Ok(McpMessage::from_json(&line)),
            Err(e) => Err(lumen_core::error::Error::Io(e.to_string())),
        }
    }

    fn write_message(&mut self, msg: &McpMessage) -> Result<()> {
        let json = msg
            .to_json()
            .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
        writeln!(self.writer, "{}", json)
            .map_err(|e| lumen_core::error::Error::Io(e.to_string()))?;
        self.writer
            .flush()
            .map_err(|e| lumen_core::error::Error::Io(e.to_string()))?;
        Ok(())
    }
}

/// Транспорт-заглушка: все операции возвращают ошибку. Используется как
/// деградация `TcpTransport::into_halves` при неудаче `try_clone`.
struct DeadTransport;

impl Transport for DeadTransport {
    fn into_halves(self) -> (Box<dyn Transport>, Box<dyn Transport>) {
        (Box::new(DeadTransport), Box::new(DeadTransport))
    }

    fn read_message(&mut self) -> Result<McpMessage> {
        Err(lumen_core::error::Error::Other("dead transport".into()))
    }

    fn write_message(&mut self, _msg: &McpMessage) -> Result<()> {
        Err(lumen_core::error::Error::Other("dead transport".into()))
    }
}

/// In-memory транспорт для unit-тестов.
///
/// Входящие сообщения кладутся через `push_incoming`, исходящие читаются через `take_outgoing`.
/// Состояние общее для всех клонов (`Arc<Mutex<…>>`), поэтому тесты могут
/// держать один клон снаружи, пока `McpServer::run` работает с другими
/// (MCP-STD-S5: чтение и запись идут на разных потоках).
#[cfg(test)]
#[derive(Clone, Default)]
pub struct VecTransport {
    inner: std::sync::Arc<std::sync::Mutex<VecTransportInner>>,
}

#[cfg(test)]
#[derive(Default)]
struct VecTransportInner {
    incoming: std::collections::VecDeque<String>,
    /// Все отправленные сервером сообщения в сериализованном виде.
    outgoing: Vec<String>,
}

#[cfg(test)]
impl VecTransport {
    /// Создать пустой транспорт.
    pub fn new() -> Self {
        Self::default()
    }

    /// Поставить в очередь входящее JSON сообщение.
    pub fn push_incoming(&mut self, json: &str) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).incoming.push_back(json.to_string());
    }

    /// Забрать все исходящие сообщения (очищает буфер).
    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.inner.lock().unwrap_or_else(|e| e.into_inner()).outgoing)
    }
}

#[cfg(test)]
impl Transport for VecTransport {
    fn into_halves(self) -> (Box<dyn Transport>, Box<dyn Transport>) {
        // Клоны делят один `Arc` — входящие и исходящие видны обеим половинам.
        (Box::new(self.clone()), Box::new(self))
    }

    fn read_message(&mut self) -> Result<McpMessage> {
        match self.inner.lock().unwrap_or_else(|e| e.into_inner()).incoming.pop_front() {
            Some(line) => Ok(McpMessage::from_json(&line)),
            None => Err(lumen_core::error::Error::Other("no more messages".into())),
        }
    }

    fn write_message(&mut self, msg: &McpMessage) -> Result<()> {
        let json = msg
            .to_json()
            .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).outgoing.push(json);
        Ok(())
    }
}

/// Дуплексный in-memory транспорт для тестов неблокирующего цикла
/// (MCP-STD-S5): в отличие от [`VecTransport`], `read_message` блокируется
/// на пустой очереди, как настоящий сокет, поэтому `McpServer::run` живёт,
/// пока тест подсовывает сообщения. Пара из [`ChanTransport::pair`]:
/// серверная половина уходит в `McpServer`, клиентская остаётся у теста.
#[cfg(test)]
pub struct ChanTransport {
    shared: std::sync::Arc<ChanShared>,
    // `Mutex` — `Receiver` сам по себе !Sync, а `Transport` требует Sync.
    incoming_rx: Option<std::sync::Mutex<std::sync::mpsc::Receiver<String>>>,
    push_tx: Option<std::sync::mpsc::Sender<String>>,
}

#[cfg(test)]
struct ChanShared {
    /// Все отправленные сервером сообщения в сериализованном виде.
    outgoing: std::sync::Mutex<Vec<String>>,
}

#[cfg(test)]
impl ChanTransport {
    /// Пара (серверная, клиентская) половин одного канала.
    pub fn pair() -> (Self, Self) {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let shared = std::sync::Arc::new(ChanShared { outgoing: std::sync::Mutex::new(Vec::new()) });
        (
            Self {
                shared: shared.clone(),
                incoming_rx: Some(std::sync::Mutex::new(rx)),
                push_tx: None,
            },
            Self { shared, incoming_rx: None, push_tx: Some(tx) },
        )
    }

    /// Поставить входящее JSON сообщение (клиентская половина).
    pub fn push(&self, json: &str) {
        if let Some(tx) = &self.push_tx {
            let _ = tx.send(json.to_string());
        }
    }

    /// Снимок всех исходящих сообщений (клиентская половина).
    pub fn outgoing(&self) -> Vec<String> {
        self.shared.outgoing.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Ручка только на чтение исходящих: не держит `push_tx`, поэтому её
    /// наличие не мешает EOF входящего канала (см. `pair`).
    pub fn probe(&self) -> Self {
        Self { shared: self.shared.clone(), incoming_rx: None, push_tx: None }
    }
}

#[cfg(test)]
impl Transport for ChanTransport {
    fn into_halves(self) -> (Box<dyn Transport>, Box<dyn Transport>) {
        let read_half = Self { shared: self.shared, incoming_rx: self.incoming_rx, push_tx: None };
        let write_half = Self { shared: read_half.shared.clone(), incoming_rx: None, push_tx: None };
        (Box::new(read_half), Box::new(write_half))
    }

    fn read_message(&mut self) -> Result<McpMessage> {
        let rx = self.incoming_rx.as_ref().expect("ChanTransport read half");
        match rx.lock().unwrap_or_else(|e| e.into_inner()).recv() {
            Ok(line) => Ok(McpMessage::from_json(&line)),
            Err(_) => Err(lumen_core::error::Error::Other("EOF".into())),
        }
    }

    fn write_message(&mut self, msg: &McpMessage) -> Result<()> {
        let json = msg
            .to_json()
            .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
        self.shared.outgoing.lock().unwrap_or_else(|e| e.into_inner()).push(json);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{McpRequest, McpMessage};
    use serde_json::json;

    #[test]
    fn vec_transport_push_pop() {
        let mut t = VecTransport::new();
        let req = McpRequest::new("initialize", json!({})).with_id(42);
        let json = serde_json::to_string(&req).unwrap();
        t.push_incoming(&json);

        let msg = t.read_message().unwrap();
        match msg {
            McpMessage::Request(r) => {
                assert_eq!(r.method, "initialize");
                assert_eq!(r.id, Some(json!(42)));
            }
            _ => panic!("expected Request"),
        }
    }

    #[test]
    fn vec_transport_empty_yields_error() {
        let mut t = VecTransport::new();
        assert!(t.read_message().is_err());
    }

    #[test]
    fn vec_transport_write_message_captured() {
        use crate::protocol::McpResponse;
        let mut t = VecTransport::new();
        let resp = McpResponse::ok(json!(1), json!({ "ok": true }));
        t.write_message(&McpMessage::Response(resp)).unwrap();
        let out = t.take_outgoing();
        assert_eq!(out.len(), 1);
        let parsed: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(parsed["result"]["ok"], true);
    }
}
