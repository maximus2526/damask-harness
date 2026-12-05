# Best practices харнесів (дослідження) → aplicado в MK-Harness 2.0

Джерела: pi (локальні docs), pi-gui (reference), відомі практики claude-code,
aider, opencode, goose, Continue. Нижче — що взято і як реалізовано.

## 1. Стислий системний промпт (pi, aider)
- Довгі system-prompt'и (''You are Claude Code…'' на 300 токенів)'' жеруть контекст.
- Практика: 10–15 рядків: роль, формат тулів, правила відповіді.
- В MK-Harness: `tools::system_prompt()` — короткий український, ~60 токенів. ✅

## 2. Обрізання tool-виводу (claude-code, opencode)
- Інструменти не мають вертати >кілька КБ: head/tail, ліміти grep-хітів.
- В MK-Harness: OUT_CAP=8000 символів, grep ≤200 хітів, read з offset/limit. ✅

## 3. Контекстна компактація (claude-code /auto-compact, pi compaction)
- Коли історія розростається — саммаризувати середню частину в один
  "context summary" message і тримати system + summary + останні ходи.
- В MK-Harness 2.0: `agent::compact_history` при перевищенні CHAR_THRESHOLD;
  саммарі робить сама модель (тим самим жерст compare до окремого API). ✅ (крок 4)

## 4. Plan → Execute → Verify (claude-code plan mode, pi)
- Складні задачі: спершу план, потім кроки, потім reflection-перевірка
  "чи готово? якщо ні — продовж". Це і є "Комплексна робота".
- В MK-Harness 2.0: `agent::run_complex` з reflection-чатом до DONE. ✅ (крок 4)

## 5. Deadline-refinement (нові практики: "допоки не ідеально")
- Оператор задає час; агент крутить цикл verify-until-DONE або до deadline,
  потім чесно reportaє стан. Ніколи не "падає" мовчки.
- В MK-Harness 2.0: `deadline: Option<Duration>` у run_complex. ✅ (крок 4)

## 6. MCP stdio, persistent (pi, claude-code)
- Один процес на сервер, namespaced тули `server__tool`, tools/list один раз.
- В MK-Harness: `mcp::McpConnection` вже є; в 2.0 додається toggle у GUI. ✅ (крок 6)

## 7. Медіа в контексті (claude-code, goose)
- Картинки як image_url data-URL у content parts; tool-результати картинок —
  як user-message з parts (tool-role часто приймає лише string).
- В MK-Harness 2.0: `openai::Content::Parts`, 📎 в GUI. ✅ (крок 3)

## 8. Сесії (pi-gui, opencode)
- Кожна розмова — окремий об'єкт зі своєю моделлю/промптом; перемикання
  без втрати історії; persistence у config.
- В MK-Harness 2.0: `config::Session` + GUI sidebar. ✅ (кроки 2, 5)

## 9. Леговість (goose philosophy)
- Минимум deps, blocking HTTP замість async-рантайма, worker-потік + mpsc для GUI.
- Вже реалізовано: ureq (без tokio), eframe, 5.1 MB release binary. ✅

## 10. Стабільність
- Кожен мережевий виклик у worker-потоці; GUI ніколи не блокується.
- Помилки → AgentEvent::Error у лог, а не плагін. ✅
