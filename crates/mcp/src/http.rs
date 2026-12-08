//! Streamable HTTP транспорт MCP (MCP-STD-S6, ADR-038): `POST/GET /mcp`
//! на `127.0.0.1:<port>` средствами SDK `rmcp`
//! (`StreamableHttpService` — tower-сервис, который мы подаём сами по
//! HTTP/1.1 поверх `std::net`/`tokio::net`).
//!
//! Аутентификация — стандартный `Authorization: Bearer <token>` (бриф S6):
//! токен профиля создаётся один раз и хранится в `<data>/mcp-http.json`
//! рядом с `profiles.db`, только для владельца машины; удаление файла
//! ротирует токен (ревокация). `Origin` с чужим хостом → 403 (защита от
//! DNS rebinding вместе с loopback-only bind и проверкой `Host` внутри
//! rmcp). TCP-транспорт `--mcp-port`/`--mcp-live-port` и мост `lumen-mcp`
//! остаются нестандартным line-delimited JSON-RPC — задокументированный
//! escape hatch для скриптов репозитория.
//!
//! Замечание к keep-alive: соединение обслуживает один HTTP-запрос и
//! закрывается (`Connection: close`) — MCP-клиенты (fetch/undici)
//! переподключаются прозрачно; SSE-ответы стримятся по кадрам.

use std::collections::HashSet;
use std::io;
use std::net::TcpListener as StdListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::server::{LumenMcp, Shared2};
use crate::transport::TrustSlot;
use lumen_driver::BrowserSession;

/// Одобренные пользовательские подключения (MCP-STD-S7): rmcp-сессии,
/// созданные после «Разрешить», и клиенты без сессии (современная эра
/// 2026-07-28 — stateless, идентичность по `clientInfo` из `_meta`).
#[derive(Default)]
struct Approvals {
    sessions: HashSet<String>,
    clients: HashSet<String>,
}

type ApprovalBook = Arc<Mutex<Approvals>>;

/// Путь к файлу профильного токена — `<data>/mcp-http.json` рядом с
/// `profiles.db` (та же формула, что `adblock::browser_data_dir`,
/// продублирована: `lumen-mcp` не зависит от `lumen-shell`).
fn token_path() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    exe_dir.join("data").join("mcp-http.json")
}

/// Профильный токен HTTP-транспорта: читать из `<data>/mcp-http.json`,
/// при отсутствии — создать (`generate_token`, 128 бит) и записать.
/// Возвращает токен для `Authorization: Bearer` и заголовка-подсказки.
pub fn profile_token() -> io::Result<String> {
    let path = token_path();
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(t) = v.get("token").and_then(|t| t.as_str())
        && !t.is_empty()
    {
        return Ok(t.to_string());
    }
    let token = lumen_core::auth::generate_token();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::json!({ "token": token }).to_string())?;
    Ok(token)
}

/// Удалить профильный токен — следующий `profile_token()` создаст новый
/// (ревокация доступа HTTP-клиентов; TCP-порты не затрагиваются).
pub fn revoke_token() -> io::Result<()> {
    match std::fs::remove_file(token_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Запустить Streamable HTTP MCP-сервер на `127.0.0.1:port`. Неблокирующий —
/// accept-цикл на отдельном потоке с tokio-рантаймом; каждая HTTP-сессия
/// получает свой `LumenMcp` поверх общего [`Shared2`] (сессия и курсоры
/// общие, вызовы сериализуются мьютексом).
///
/// `token` — значение `Authorization: Bearer`; `Origin` валидируется
/// rmcp по loopback-списку, `Host` — тоже (DNS-rebinding защита SDK).
pub fn spawn_http<S>(port: u16, token: String, shared: Arc<Shared2<S>>) -> io::Result<()>
where
    S: BrowserSession + Send + Sync + 'static,
{
    let std_listener = StdListener::bind(("127.0.0.1", port))?;
    std_listener.set_nonblocking(true)?;
    let bound = std_listener.local_addr()?.port();
    eprintln!("[mcp-http] слушает http://127.0.0.1:{bound}/mcp");
    // MCP-STD-S7: одноразовый код доверия (заголовок `X-Lumen-Trust`) и
    // книга одобрений сессий/клиентов — общие на все соединения порта.
    let trust: TrustSlot = Arc::new(Mutex::new(Some(lumen_core::auth::generate_token())));
    if let Ok(guard) = trust.lock()
        && let Some(code) = guard.as_ref()
    {
        eprintln!("[mcp-http] trust: {code}");
    }
    let approvals: ApprovalBook = Arc::new(Mutex::new(Approvals::default()));
    thread::Builder::new()
        .name("lumen-mcp-http".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("[mcp-http] runtime: {e}");
                    return;
                }
            };
            rt.block_on(accept_loop(std_listener, token, shared, trust, approvals));
        })?;
    Ok(())
}

async fn accept_loop<S>(
    listener: StdListener,
    token: String,
    shared: Arc<Shared2<S>>,
    trust: TrustSlot,
    approvals: ApprovalBook,
) where
    S: BrowserSession + Send + Sync + 'static,
{
    // rmcp tower-сервис: сессии для legacy-клиентов, stateless для
    // 2026-07-28; json_response — простые вызовы отвечают
    // application/json, SSE — только когда уведомление опередило ответ.
    let mut config = StreamableHttpServerConfig::default();
    config.json_response = true;
    // Origin: только loopback-хосты (браузерные клиенты с чужого origin
    // отклоняются 403 ещё до rmcp).
    config.allowed_origins = vec![
        "http://localhost:*".into(),
        "http://127.0.0.1:*".into(),
        "http://[::1]:*".into(),
        "https://localhost:*".into(),
        "https://127.0.0.1:*".into(),
        "https://[::1]:*".into(),
    ];
    let service = StreamableHttpService::new(
        {
            let shared = shared.clone();
            move || Ok(LumenMcp::from_shared(shared.clone()))
        },
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[mcp-http] listener: {e}");
            return;
        }
    };
    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let service = service.clone();
                let token = token.clone();
                let trust = Arc::clone(&trust);
                let approvals = Arc::clone(&approvals);
                tokio::spawn(async move {
                    if let Err(e) = handle_conn(stream, service, token, trust, approvals).await {
                        eprintln!("[mcp-http] connection: {e}");
                    }
                });
            }
            Err(e) => {
                eprintln!("[mcp-http] accept: {e}");
                break;
            }
        }
    }
}

/// Верхний лимит HTTP-заголовков (request line + headers).
const MAX_HEAD: usize = 64 * 1024;

/// Обслужить одно TCP-соединение: один HTTP-запрос → один ответ →
/// `Connection: close`. Запросы не к `/mcp`, без Bearer-токена или с чужим
/// `Origin` отсекаются до rmcp.
async fn handle_conn<S>(
    stream: TcpStream,
    service: StreamableHttpService<LumenMcp<S>, LocalSessionManager>,
    token: String,
    trust: TrustSlot,
    approvals: ApprovalBook,
) -> io::Result<()>
where
    S: BrowserSession + Send + Sync + 'static,
{
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let Some((head, leftover)) = read_head(&mut reader).await? else {
        return Ok(());
    };
    let (method, path, headers) = parse_head(&head)?;

    // ── Маршрут и предохранители ──
    let path_only = path.split('?').next().unwrap_or("");
    if path_only != "/mcp" {
        return write_response(
            &mut writer,
            error_response(StatusCode::NOT_FOUND, "{\"error\":\"not found\"}", &[]),
        )
        .await;
    }

    // Bearer-токен: Authorization обязателен на всех методах.
    let auth = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    let bearer = auth
        .strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .unwrap_or("")
        .trim();
    if bearer.is_empty() || !lumen_core::auth::tokens_match(&token, bearer) {
        return write_response(
            &mut writer,
            error_response(
                StatusCode::UNAUTHORIZED,
                "{\"error\":\"missing or invalid bearer token\"}",
                &[("www-authenticate", "Bearer")],
            ),
        )
        .await;
    }

    // Origin: rmcp валидирует по allowed_origins (loopback) — но только
    // если заголовок доехал; дублируем проверку здесь для однозначности:
    // чужой Origin → 403 ещё до сервиса.
    if let Some(origin) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("origin"))
        .map(|(_, v)| v.as_str())
        && !origin_allowed(origin)
    {
        return write_response(
            &mut writer,
            error_response(StatusCode::FORBIDDEN, "{\"error\":\"forbidden origin\"}", &[]),
        )
        .await;
    }

    // ── Тело ──
    // `read_head` читает через BufReader и мог захватить начало тела
    // вместе с заголовками — `leftover` склеиваем перед сокетом.
    let has_body = method != Method::GET && method != Method::HEAD;
    let mut body_reader = BufReader::new((&leftover[..]).chain(&mut reader));
    let body = read_body(&mut body_reader, &headers, has_body).await?;

    // ── MCP-STD-S7: согласие пользователя на управление ──
    // Одобренная сессия проходит без вопросов; `initialize` и клиенты
    // без сессии (современная эра — stateless) спрашивают chrome-диалог
    // (до 60 с, отказ → 403). `X-Lumen-Trust` с одноразовым кодом
    // обходит диалог — его предъявляет `--launch`-совместимый клиент.
    let session_id = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("mcp-session-id"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|s| !s.is_empty());
    let trusted = trust_consumed(&trust, &headers);
    let allowed = consent_allows(&approvals, &body, session_id.as_deref(), trusted).await;
    if !allowed {
        return write_response(
            &mut writer,
            error_response(StatusCode::FORBIDDEN, "{\"error\":\"control not consented\"}", &[]),
        )
        .await;
    }

    let mut builder = Request::builder().method(method.clone()).uri(&path);
    for (k, v) in &headers {
        // Hop-by-hop и служебные заголовки не передаём сервису;
        // `Host` сохраняем — rmcp проверяет его против allowed_hosts
        // (DNS-rebinding защита).
        if matches!(
            k.to_ascii_lowercase().as_str(),
            "content-length" | "transfer-encoding" | "connection"
        ) {
            continue;
        }
        builder = builder.header(k.as_str(), v.as_str());
    }
    let request = builder
        .body(Full::new(Bytes::from(body)))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let response = service.handle(request).await;
    // Сессия создана по согласованному запросу — фиксируем `mcp-session-id`
    // из ответа, чтобы последующие запросы проходили без повторного диалога.
    if session_id.is_none()
        && let Some(sid) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
    {
        approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sessions
            .insert(sid.to_string());
    }
    write_response(&mut writer, response).await
}

/// Заголовок `X-Lumen-Trust`: одноразовый код доверия. Совпал — код
/// потребляется (общий слот на все соединения порта), согласие не
/// спрашивается для этого запроса и его сессии.
fn trust_consumed(trust: &TrustSlot, headers: &[(String, String)]) -> bool {
    let provided = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-lumen-trust"))
        .map(|(_, v)| v.trim())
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

/// clientInfo запроса: имя для диалога, ключ клиента для stateless-эры,
/// признак `initialize` (каждое новое подключение спрашивает заново).
struct ClientInfo {
    name: String,
    /// `name@version` — ключ одобрения клиента без сессии.
    key: Option<String>,
    is_initialize: bool,
    /// В теле есть JSON-RPC *запрос* (id + method). Уведомления и
    /// не-JSON проходят без согласия — исполнять им нечего, rmcp сам
    /// ответит протокольной ошибкой.
    has_request: bool,
}

/// Вытащить clientInfo из JSON-RPC тела: `params.clientInfo` у
/// `initialize`, `params._meta["io.modelcontextprotocol/clientInfo"]` у
/// остальных запросов современной эры. Тело может быть массивом
/// (batch) — берём первое найденное.
fn body_client_info(body: &[u8]) -> ClientInfo {
    let mut info = ClientInfo {
        name: String::new(),
        key: None,
        is_initialize: false,
        has_request: false,
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return info;
    };
    let elements: Vec<&serde_json::Value> = match &v {
        serde_json::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    for el in elements {
        let method = el.get("method").and_then(|m| m.as_str()).unwrap_or("");
        if method == "initialize" {
            info.is_initialize = true;
        }
        if !method.is_empty() && el.get("id").is_some() {
            info.has_request = true;
        }
        let params = el.get("params").unwrap_or(&serde_json::Value::Null);
        // initialize: params.clientInfo; прочие: params._meta[clientInfo]
        // (ключ literally содержит '/', в JSON-pointer — '~1').
        let ci = if method == "initialize" {
            params.get("clientInfo")
        } else {
            params.pointer("/_meta/io.modelcontextprotocol~1clientInfo")
        };
        if let Some(ci) = ci {
            if info.name.is_empty()
                && let Some(n) = ci.get("name").and_then(|n| n.as_str())
                && !n.is_empty()
            {
                info.name = n.to_string();
            }
            if info.key.is_none()
                && let (Some(n), Some(ver)) = (
                    ci.get("name").and_then(|n| n.as_str()),
                    ci.get("version").and_then(|n| n.as_str()),
                )
                && !n.is_empty()
            {
                info.key = Some(format!("{n}@{ver}"));
            }
        }
    }
    info
}

/// Решить, пропускать ли запрос к rmcp (MCP-STD-S7). `false` — 403.
/// Не-запросы (уведомления, битое тело, GET без сессии) проходят —
/// исполнять без сессии/согласия им нечего, rmcp ответит ошибкой.
/// Запрос без clientInfo — согласовываемый «MCP-клиент»: доверять
/// нельзя по признаку «не распознали», поэтому спрашиваем каждый раз
/// (ключа клиента нет — в книгу одобрений не пишется).
async fn consent_allows(
    approvals: &ApprovalBook,
    body: &[u8],
    session_id: Option<&str>,
    trusted: bool,
) -> bool {
    // Запрос к уже одобренной сессии — без вопросов.
    if let Some(sid) = session_id {
        return approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sessions
            .contains(sid);
    }
    let info = body_client_info(body);
    if !info.has_request {
        return true;
    }
    if trusted {
        if let Some(key) = &info.key {
            approvals
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clients
                .insert(key.clone());
        }
        return true;
    }
    // `initialize` — новое подключение: спрашиваем при каждом.
    // Клиент без сессии — один раз на clientInfo за жизнь процесса.
    if !info.is_initialize
        && let Some(key) = &info.key
        && approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clients
            .contains(key)
    {
        return true;
    }
    let name = if info.name.is_empty() {
        "MCP-клиент".to_string()
    } else {
        info.name.clone()
    };
    // Брокер блокирующий — уводим в spawn_blocking, чтобы не вставать
    // tokio-воркер на 60 с.
    let allowed = tokio::task::spawn_blocking(move || crate::consent::request_consent(&name))
        .await
        .unwrap_or(false);
    if allowed && let Some(key) = &info.key {
        approvals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clients
            .insert(key.clone());
    }
    allowed
}

/// HTTP-ответ с текстовым телом (JSON-ошибки предохранителей).
fn error_response(
    status: StatusCode,
    body: &str,
    extra: &[(&str, &str)],
) -> Response<http_body_util::combinators::BoxBody<Bytes, std::convert::Infallible>> {
    let mut builder = Response::builder()
        .status(status)
        .header("content-type", "application/json");
    for (k, v) in extra {
        builder = builder.header(*k, *v);
    }
    builder
        .body(Full::new(Bytes::from(body.to_string())).boxed())
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

/// Прочитать HTTP-заголовки до `\r\n\r\n` (лимит [`MAX_HEAD`]).
/// Возвращает (заголовки с терминатором, хвост за терминатором — начало
/// тела, которое BufReader мог прочитать вперёд).
async fn read_head<R>(reader: &mut BufReader<R>) -> io::Result<Option<(Vec<u8>, Vec<u8>)>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(pos) = find_double_crlf(&buf) {
            let end = pos + 4;
            let leftover = buf.split_off(end);
            buf.truncate(end);
            return Ok(Some((buf, leftover)));
        }
        if buf.len() >= MAX_HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "headers too large"));
        }
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None); // EOF до конца заголовков
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Разобранная шапка запроса: метод, path с query, заголовки
/// (имена сохраняют регистр).
type Head = (Method, String, Vec<(String, String)>);

/// Разобрать head-буфер: request line + заголовки.
fn parse_head(head: &[u8]) -> io::Result<Head> {
    let text = std::str::from_utf8(head)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let head_text = text.split("\r\n\r\n").next().unwrap_or("");
    let mut lines = head_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .and_then(|m| m.parse::<Method>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad request line"))?;
    let path = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad request line"))?
        .to_string();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok((method, path, headers))
}

/// Origin разрешён, если его host — loopback (localhost/127.0.0.1/[::1],
/// любой порт, http/https). Невалидный Origin → запрещён. Парсинг ручной:
/// `url` — транзитивная зависимость, в прямые не добавляем.
fn origin_allowed(origin: &str) -> bool {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    let Some(rest) = rest else { return false };
    // host[:port] — берём часть до '/', затем host до ':'.
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(inner) = authority.strip_prefix('[') {
        // [::1]:port — host внутри скобок
        inner.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Прочитать тело запроса: `Content-Length` или `Transfer-Encoding: chunked`.
/// Для методов без тела (GET/DELETE) возвращает пустой буфер, не читая.
async fn read_body<R>(
    reader: &mut BufReader<R>,
    headers: &[(String, String)],
    has_body: bool,
) -> io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    if !has_body {
        return Ok(Vec::new());
    }
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    if let Some(len) = get("content-length") {
        let len: usize = len
            .trim()
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad content-length"))?;
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await?;
        return Ok(buf);
    }
    if get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        return read_chunked(reader).await;
    }
    Ok(Vec::new())
}

/// Прочитать тело в chunked-кодировке до нулевого чанка.
async fn read_chunked<R>(reader: &mut BufReader<R>) -> io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut out = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = tokio::io::AsyncBufReadExt::read_line(reader, &mut line).await?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "chunked: eof"));
        }
        let size_hex = line.trim().split(';').next().unwrap_or("");
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk size"))?;
        if size == 0 {
            // trailer-заголовки до пустой строки — игнорируем
            loop {
                line.clear();
                let n = tokio::io::AsyncBufReadExt::read_line(reader, &mut line).await?;
                if n == 0 || line.trim().is_empty() {
                    break;
                }
            }
            return Ok(out);
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader.read_exact(&mut out[start..]).await?;
        // CRLF после данных чанка
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await?;
    }
}

/// Записать HTTP-ответ: status line, заголовки, тело чанками
/// (`transfer-encoding: chunked` — SSE-стримы не буферизуются).
/// Соединение закрывается после ответа (`Connection: close`).
async fn write_response(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    response: Response<http_body_util::combinators::BoxBody<Bytes, std::convert::Infallible>>,
) -> io::Result<()> {
    let (parts, mut body) = response.into_parts();
    let status = parts.status;
    let reason = status.canonical_reason().unwrap_or("OK");
    let mut head = format!("HTTP/1.1 {} {}\r\n", status.as_u16(), reason);
    for (name, value) in &parts.headers {
        let n = name.as_str().to_ascii_lowercase();
        // Hop-by-hop и длину тела выставляем сами (chunked).
        if matches!(
            n.as_str(),
            "connection" | "keep-alive" | "transfer-encoding" | "content-length" | "trailer"
        ) {
            continue;
        }
        head.push_str(&format!("{}: {}\r\n", name.as_str(), value.to_str().unwrap_or("")));
    }
    head.push_str("connection: close\r\ntransfer-encoding: chunked\r\n\r\n");
    writer.write_all(head.as_bytes()).await?;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| io::Error::other(e.to_string()))?;
        if let Ok(data) = frame.into_data()
            && !data.is_empty()
        {
            writer
                .write_all(format!("{:x}\r\n", data.len()).as_bytes())
                .await?;
            writer.write_all(&data).await?;
            writer.write_all(b"\r\n").await?;
        }
    }
    writer.write_all(b"0\r\n\r\n").await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    /// Простейший HTTP/1.1 клиент: один запрос → статус + тело.
    fn http_request(port: u16, raw: &str) -> (u16, String) {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        stream
            .write_all(raw.as_bytes())
            .unwrap_or_else(|e| panic!("write: {e}"));
        let mut buf = Vec::new();
        loop {
            let mut chunk = [0u8; 8192];
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break, // таймаут — берём что есть
            }
        }
        let text = String::from_utf8_lossy(&buf).to_string();
        let status: u16 = text
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (status, text)
    }

    fn spawn_test(port: u16, token: &str) -> std::thread::JoinHandle<()> {
        spawn_test_trust(port, token, "test-trust-code")
    }

    /// Тестовый сервер с known-кодом доверия: `X-Lumen-Trust:
    /// test-trust-code` обходит диалог согласия (MCP-STD-S7) — иначе
    /// `initialize` ждал бы UI до 60 с.
    fn spawn_test_trust(port: u16, token: &str, trust_code: &str) -> std::thread::JoinHandle<()> {
        let shared = crate::server::LumenMcp::shared_state(
            lumen_driver::InProcessSession::new(),
        );
        let listener = StdListener::bind(("127.0.0.1", port)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let token = token.to_string();
        let trust: TrustSlot = Arc::new(Mutex::new(Some(trust_code.to_string())));
        let approvals: ApprovalBook = Arc::new(Mutex::new(Approvals::default()));
        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(accept_loop(listener, token, shared, trust, approvals));
        })
    }

    fn free_port() -> u16 {
        StdListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn origin_allowed_only_loopback() {
        assert!(origin_allowed("http://localhost:3000"));
        assert!(origin_allowed("http://127.0.0.1:8080"));
        assert!(origin_allowed("https://[::1]:443"));
        assert!(!origin_allowed("http://evil.example"));
        assert!(!origin_allowed("https://localhost.evil.example"));
        assert!(!origin_allowed("null"));
        assert!(!origin_allowed("file://"));
    }

    /// 401 без токена и с неверным токеном; 403 чужому Origin; валидный
    /// Bearer доходит до rmcp (бриф S6: тесты доступа).
    #[test]
    fn bearer_origin_and_route_guards() {
        let port = free_port();
        let _server = spawn_test(port, "s3cret");
        std::thread::sleep(std::time::Duration::from_millis(100));

        let post = |auth: &str, origin: &str| {
            format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{auth}{origin}Content-Length: 2\r\n\r\n{{}}"
            )
        };

        // Без Authorization → 401.
        let (status, text) = http_request(port, &post("", ""));
        assert_eq!(status, 401, "{text}");
        assert!(text.to_ascii_lowercase().contains("www-authenticate"), "{text}");

        // Неверный токен → 401.
        let (status, text) =
            http_request(port, &post("Authorization: Bearer wrong\r\n", ""));
        assert_eq!(status, 401, "{text}");

        // Чужой Origin при верном токене → 403.
        let (status, text) = http_request(
            port,
            &post(
                "Authorization: Bearer s3cret\r\n",
                "Origin: http://evil.example\r\n",
            ),
        );
        assert_eq!(status, 403, "{text}");

        // Верный токен + код доверия (обход диалога S7) → initialize
        // доходит до rmcp и получает JSON-RPC-ответ (200, в теле — result
        // серверной инициализации).
        let init = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":"#,
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"#,
            r#""clientInfo":{"name":"t","version":"0"}}}"#,
        );
        let raw = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer s3cret\r\nX-Lumen-Trust: test-trust-code\r\nContent-Length: {}\r\n\r\n{init}",
            init.len(),
        );
        let (status, text) = http_request(port, &raw);
        assert_eq!(status, 200, "{text}");
        assert!(text.contains("\"result\""), "{text}");

        // Чужой путь → 404 даже с токеном.
        let (status, _) = http_request(
            port,
            &format!(
                "GET /nope HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer s3cret\r\n\r\n"
            ),
        );
        assert_eq!(status, 404);
    }

    #[test]
    fn denied_consent_is_403() {
        let _g = crate::consent::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::consent::uninstall_ui();
        crate::consent::install_ui(Arc::new(|| {}));
        // Ответчик сразу отклоняет — соединение не ждёт 60 с.
        let answerer = thread::spawn(|| {
            for _ in 0..400 {
                if let Some(req) = crate::consent::take_pending() {
                    crate::consent::answer(req.id, false);
                    return req.client;
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            String::new()
        });
        let port = 9700 + (std::process::id() % 100) as u16;
        let handle = spawn_test(port, "s3cret");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let init = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":"#,
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"#,
            r#""clientInfo":{"name":"intruder","version":"0"}}}"#,
        );
        let raw = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer s3cret\r\nContent-Length: {}\r\n\r\n{init}",
            init.len(),
        );
        let (status, text) = http_request(port, &raw);
        assert_eq!(status, 403, "{text}");
        assert_eq!(answerer.join().unwrap(), "intruder");
        crate::consent::uninstall_ui();
        drop(handle);
    }

    #[test]
    fn body_client_info_flags_requests_only() {
        // Запрос с clientInfo — согласовываемый.
        let info = body_client_info(
            br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"_meta":{"io.modelcontextprotocol/clientInfo":{"name":"zcode","version":"1"}}}}"#,
        );
        assert!(info.has_request);
        assert!(!info.is_initialize);
        assert_eq!(info.name, "zcode");
        assert_eq!(info.key.as_deref(), Some("zcode@1"));
        // initialize — тоже запрос, клиент из params.clientInfo.
        let info = body_client_info(
            br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"init","version":"2"}}}"#,
        );
        assert!(info.has_request && info.is_initialize);
        // Уведомление (нет id) — не запрос: согласие не спрашивается.
        let info = body_client_info(
            br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(!info.has_request);
        // Битое тело — не запрос.
        let info = body_client_info(b"not json");
        assert!(!info.has_request);
    }
}
