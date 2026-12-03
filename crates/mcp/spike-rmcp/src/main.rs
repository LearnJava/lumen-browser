//! Спайк MCP-STD-S0: минимальный MCP-сервер на официальном SDK `rmcp`.
//!
//! Проверяет форму интеграции, которую предлагает вариант A (ADR-038):
//! синхронный [`BrowserSession`] живёт в `Arc<Mutex<S>>`, инструменты
//! асинхронные по макросам `#[tool]`/`#[tool_router]`/`#[tool_handler]`,
//! каждый вызов сессии уходит в `spawn_blocking`, транспорт — stdio.
//! Определения и тела инструментов остаются свои — здесь только слой
//! протокола и транспорта.
//!
//! Запуск (без `initialize` — современная эра протокола: клиент шлёт
//! версию в `_meta` каждого запроса):
//! ```text
//! echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | cargo run
//! ```

use std::sync::{Arc, Mutex};

use lumen_core::ext::{BrowserSession, NullBrowserSession};
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::router::tool::ToolRouter,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};

/// Сервер спайка: один владелец сессии, маршрутизатор инструментов SDK.
#[derive(Clone)]
struct SpikeServer {
    session: Arc<Mutex<NullBrowserSession>>,
    tool_router: ToolRouter<Self>,
}

/// Аргументы `navigate`: в rmcp 3.x тело запроса приходит обёрткой
/// `Parameters<T>` (T: Deserialize + JsonSchema), а не голым типом.
#[derive(serde::Deserialize, schemars::JsonSchema)]
struct NavigateArgs {
    url: String,
}

#[tool_router]
impl SpikeServer {
    fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(NullBrowserSession)),
            tool_router: Self::tool_router(),
        }
    }

    /// Чтение (`&self`): a11y-дерево. Синхронный вызов сессии — в
    /// блокирующий поток, executor tokio не занимается ожиданием движка.
    #[tool(description = "Snapshot of the accessibility tree of the current page")]
    async fn a11y_tree(&self) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let tree = tokio::task::spawn_blocking(move || {
            let session = session.lock().map_err(|e| e.to_string())?;
            session.a11y_tree().map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| ErrorData::internal_error(format!("join error: {e}"), None))?
        .map_err(|e| ErrorData::internal_error(e, None))?;

        let json = serde_json::to_string(&tree)
            .map_err(|e| ErrorData::internal_error(format!("serialize: {e}"), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
    }

    /// Мутация (`&mut self`): навигация. Тот же путь, что и у чтений —
    /// `MutexGuard` даёт `&mut` через `DerefMut`.
    #[tool(description = "Navigate the session to a URL")]
    async fn navigate(
        &self,
        Parameters(args): Parameters<NavigateArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let url = args.url;
        let url = tokio::task::spawn_blocking(move || {
            let mut session = session.lock().map_err(|e| e.to_string())?;
            session.navigate(&url).map_err(|e| e.to_string())?;
            Ok::<_, String>(url)
        })
        .await
        .map_err(|e| ErrorData::internal_error(format!("join error: {e}"), None))?
        .map_err(|e| ErrorData::internal_error(e, None))?;

        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "navigate requested: {url}"
        ))]))
    }
}

#[tool_handler]
impl ServerHandler for SpikeServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("lumen-rmcp-spike", "0.0.0"))
            .with_instructions("MCP-STD-S0 spike: one tool over the sync BrowserSession trait")
    }
}

fn main() {
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_io().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("rmcp-spike: runtime: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = runtime.block_on(run()) {
        eprintln!("rmcp-spike: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let server = SpikeServer::new();
    let running = server.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
