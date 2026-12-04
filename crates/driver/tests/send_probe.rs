//! Страж `Send` для сессий драйвера: `McpServer::run` (MCP-STD-S5) исполняет
//! `BrowserSession`-вызовы на отдельном рабочем потоке, поэтому сессии
//! обязаны оставаться `Send`. Если этот тест перестанет собираться —
//! пересмотрите архитектуру `crates/mcp/src/server.rs`.

fn assert_send<T: Send>() {}

#[test]
fn sessions_are_send() {
    assert_send::<lumen_driver::InProcessSession>();
    assert_send::<lumen_driver::LiveWindowSession>();
    assert_send::<lumen_driver::WinitSession>();
}
