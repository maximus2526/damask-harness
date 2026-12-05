# MK-Harness — план (Rust, Win11, low-resource)

Мета: легка GUI-програма для запуску локальних LLM через OpenAI v1 endpoint,
з вибором рівня мислення, агентським кодинг-циклом (зменшений набір тулів з Pi)
і підтримкою MCP (stdio).

## Крок 1. Scaffold
- Створити Cargo.toml + src/main.rs (eframe/egui, ureq, serde, serde_json).
- Перевірка: `cargo check` → OK. (~3 хв)

## Крок 2. config.rs
- Збереження налаштувань (base_url, model, reasoning level, api key) у %APPDATA%/MK-Harness/config.json.
- Перевірка: `cargo test config` → OK. (~3 хв)

## Крок 3. openai.rs
- HTTP-клієнт v1/chat/completions + SSE-стрімінг (парсинг `data:` рядків).
- Перевірка: `cargo test openai` (unit-тест SSE-парсера) → OK. (~5 хв)

## Крок 4. tools.rs (зменшений pi-набір)
- bash, read, write, edit, ls, grep. Стисла JSON-схема для tools API.
- Перевірка: `cargo test tools` → OK. (~5 хв)

## Крок 5. mcp.rs (MCP stdio client)
- Spawn процесу, JSON-RPC 2.0 через stdin/stdout: initialize, tools/list, tools/call.
- Перевірка: `cargo test mcp` (framing/parse-тести) → OK. (~5 хв)

## Крок 6. agent.rs
- Агентський цикл: send → tool_calls → execute (built-in або MCP) → repeat, з лімітом кроків.
- Перевірка: `cargo test agent` → OK. (~5 хв)

## Крок 7. gui.rs
- egui-вікно: панель endpoint/model/thinking (none|low|medium|high), чат, статус тулів, MCP-сервери.
- Перевірка: `cargo check` → OK. (~8 хв)

## Крок 8. Фінал
- `cargo build --release && cargo test` — усе зелене, бінарник у target/release. (~3 хв)

---

## Статус виконання (перевірено командами)

- Крок 1: cargo check -> Finished (34.77s)
- Крок 2: cargo test config -> 2 passed
- Крок 3: cargo test -> 6 passed
- Крок 4: cargo test tools -> 6 passed
- Крок 5: cargo test mcp + tests/mcp_integration -> 4+1 passed (реальний spawn mock MCP)
- Крок 6: cargo test agent -> 3 passed
- Крок 7: cargo check -> Finished; 15 unit + 1 integration passed
- Крок 8: cargo build --release -> target/release/mk-harness.exe (5.1 MB); cargo test --release -> 16 passed; GUI smoke-тест (процес запущено і завершено)
