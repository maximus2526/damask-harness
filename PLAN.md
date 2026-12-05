# PLAN v2 — MK-Harness 2.0 (сесії, медіа, комплексна робота, новий дизайн)

Протокол: кожен крок докидається тільки після реальної команди-доказу.

## Крок 1. Дослідження practices харнесів → `docs/HARNESS_NOTES.md`
- Виписати найкраще з pi / claude-code / aider / opencode / goose:
  compact system prompt, tool-output truncation, context compaction (summarize),
  plan→execute→verify цикл, deadline-refinement, MCP stdio, subagents.
- Доказ: `test -s docs/HARNESS_NOTES.md && wc -l docs/HARNESS_NOTES.md` (>30 рядків). ~10 хв

## Крок 2. Config v2: API-підключення в налаштуваннях + сесії
- `Config { api: ApiSettings{base_url, api_key}, max_steps, mcp_servers, sessions: Vec<Session>, active: usize }`
- `Session { id, name, model, thinking, history: Vec<Message> }`; міграція зі старого config.json.
- Доказ: `cargo test config` (нові тести: міграція, add/remove session, persistence). ~20 хв

## Крок 3. Медіа: мультимодальний content (текст + image_url data-URL)
- `Content::Text | Content::Parts(Vec<Part>)`; Part::Text/ImageUrl; image → base64 data URL.
- Тул `read` для картинок → маркер; агент докладає зображення у tool-результат (user-part).
- Доказ: `cargo test openai_media` (серіалізація content parts, base64 data URL, tool attach). ~25 хв

## Крок 4. Агент 2.0: compaction + комплексна робота + time-budget
- `compact_history`: коли історія > порога — chat_fn-саммарі → один summary-message.
- `run_complex`: цикл plan→execute→verify (reflection-чіт "DONE?"), опційний deadline
  (працює поки не DONE або час вичерпано), події Progress/Compacted/ComplexDone.
- Доказ: `cargo test agent` (скриптовані chat_fn: compaction, complex до DONE, deadline-стоп). ~30 хв

## Крок 5. GUI-редизайн + панель керування сесією
- Лівa панель: список сесій (+/×/rename), обрана сесія.
- Центр: чат з медіа-вкладеннями, кнопка 📎 (rfd file dialog), status-bar.
- Панель керування: модель (combo), thinking (combo), кнопки "Надіслати" /
  "Комплексна робота" з полем хвилин (0 = без ліміту), прогрес-індікатор.
- Налаштування (окремий сектор): API base/key, max steps, MCP-сервери.
- Покращений visuals: spacing, colors, headings, separator, dark theme.
- Доказ: `cargo check` + smoke-запуск. ~40 хв

## Крок 6. MCP у GUI: список серверів, статус, вкл/викл
- Показувати MCP-тули обраної сесії; toggle серверів; помилки в лог.
- Доказ: `cargo check` + існуючий integration-тест MCP Зелений. ~15 хв

## Крок 7. Фінал
- `cargo test` (усі) + `cargo build --release` + smoke + git commit + PLAN-статус.
- Доказ: вивід `cargo test` (0 failed), `ls -la target/release/mk-harness.exe`, smoke tasklist. ~15 хв

## Статус виконання v2 (перевірено командами)
- [x] Крок 1: `docs/HARNESS_NOTES.md` (51 рядок).
- [x] Крок 2: Config v2 (api/sessions) + міграція v1 — `cargo test config` → 4 passed.
- [x] Крок 3: Медіа (base64, data URL, `[MEDIA:]`-маркер) — 3 media-тести, 21 passed сумарно.
- [x] Крок 4: `compact_history` + `run_complex` (deadline, MAX_ROUNDS, reflection DONE)
      — `cargo test` → 24 passed; GUI обробляє Compacted/Progress/ComplexDone.
- [x] Крок 5: GUI v2 — сесії (侧 панель: +/×/перемикання), панель керування
      (модель/thinking/Комплексна робота + хвилини), 📎 rfd-вкладення,
      окремі налаштування; `cargo check` чистий; smoke PID 19820 (~86 MB debug).
- [x] Крок 6: MCP у GUI — toggle `enabled` (агент фільтрує вимкнені), кнопка
      «🔌 Показати MCP-тули» (огляд увімкнених серверів у лог); `cargo test` → 24+1 passed.
- [x] Крок 7: `cargo test --release` → 24 passed + 1 integration; release-білд
      `target/release/mk-harness.exe` = 5 259 776 bytes; smoke PID 29100 (~69 MB); git commit.

# PLAN v3 — GUI рівня pi-gui / Claude Code (дедлайн 01:10)

## Крок 8. План v3 (цей розділ)
Доказ: `tail PLAN.md`. ~2 хв

## Крок 9. Стрімінг відповіді в реальному часі
- `stream_chat(..., on_delta: &mut dyn FnMut(String))` — дельти з feed_sse.
- `ChatFn` отростягає 4-й параметр-коlexer; `run_turn` прокидає `AgentEvent::Delta`.
- GUI: живий буфер «печатается…» у чаті, фінал = остаточне повідомлення.
- Тест: `stream_delta_callback_receives_chunks` (SSE-рядки напряму через feed_sse-подібний шлях)
  + існуючі агент-тести.green.
Доказ: `cargo test` → 25+ passed. ~5 хв

## Крок 10. Markdown + візуальні бабли
- egui_extras::Markdown для асистент-повідомлень (код-блоки моноширинно).
- Бабли: юзер (праворуч/акцент), асистент (ліворуч), системні/помилки — червоним.
Доказ: `cargo check` чистий + smoke. ~3 хв

## Крок 11. Тул-кол-секції + статус-бар + клавіші
- Інструменти групувати в `CollapsingHeader` «🔧 виклики тулів» (не звалювати в лог).
- Статус-бар: сесія • модель • мислення • кроки (з Status-подій).
- Ctrl+Enter → Комплексна робота; Esc — очистити ввід.
Доказ: `cargo check` + smoke. ~4 хв

## Крок 12. Фінал v3
- `cargo test --release`, `cargo build --release`, smoke, git commit, статус PLAN.
Доказ: вивід тестів 0 failed + ls exe + tasklist. ~4 хв

## Стан v3 (частково, дедлайн 01:10)
- [x] Крок 9: стрімінг — `stream_chat` з SSE-дельтами, `AgentEvent::Delta`, живий буфер `live` у GUI (`✍ …▌`), wrapper-калбек у воркері (tx.clone). 25 тестів + 1 інтеграційний — GREEN.
- [x] Крок 11 (частково): статус-рядок (стан/сесія/історія) у нижній панелі.
- [ ] Крок 10: markdown (egui_extras) + bubbles — не встиг (HRTB-блок з'їв час).
- [ ] Крок 11 (залишок): CollapsingHeader для тул-викликів, Ctrl+Enter/Esc.
- Реліз: `target/release/mk-harness.exe` 5 260 288 B, smoke OK. Коміти: `ee4359c`, `63a6632`.
