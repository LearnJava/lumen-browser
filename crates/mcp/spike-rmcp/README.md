# rmcp-spike — эталон интеграции MCP-STD-S0 (ADR-038)

Минимальный MCP-сервер на официальном SDK `rmcp` 3.12: stdio-транспорт,
два инструмента (`a11y_tree` — чтение `&self`, `navigate` — мутация `&mut self`)
над синхронным трейтом `BrowserSession` из `lumen-core`. Каждый вызов сессии
уходит в `tokio::task::spawn_blocking`; сессия живёт в `Arc<Mutex<S>>`.

**Статус:** спайк, не production. Свой workspace (пустой `[workspace]` в
Cargo.toml) — крейт не член workspace Lumen, CI его не собирает, гейты на него
не действуют. Производственный перенос — MCP-STD-S2, спайк поглощается им
(паттерн и API-заметки в [ADR-038](../../../docs/decisions/ADR-038-mcp-protocol-layer-on-rmcp.md)).

**Зачем живёт в репозитории:** фиксирует форму интеграции и неочевидные детали
API rmcp 3.x, найденные при спайке:

- аргументы инструментов приходят обёрткой `Parameters<T>`
  (`T: Deserialize + JsonSchema`); дерив `schemars::JsonSchema` генерирует пути
  к `schemars` напрямую — крейт нужен как прямая зависимость;
- `ServerHandler::get_info` возвращает `ServerConfig` (= `InitializeResult`),
  модельные структуры non-exhaustive — собираются билдерами
  (`ServerCapabilities::builder().enable_tools().build()`);
- набор фич из README rmcp: `default-features = false` + `base64`, `macros`,
  `server`, `transport-io` — без `chrono` (RUSTSEC-2026-0543) и без клиентских
  фич (иначе в дерево входит `reqwest`).

## Запуск

```bash
CARGO_TARGET_DIR=.tmp/spike-target cargo run   # из этого каталога
```

Живая проба: `.tmp/rmcp-deps-spike/probe.py` — шлёт по stdio рукопожатие
`initialize` (2025-06-18), `tools/list`, `tools/call` обоих инструментов и
печатает ответы.
