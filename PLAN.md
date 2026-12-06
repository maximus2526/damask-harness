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

# PLAN v4 — Автономне виконання (неські години)

Мета: реалізувати все обговорене (план-панель, прогрес+ETA, події, цикл якості,
logprobs-харнес, скайли/пам'ять/режими) у `src/gui.rs` + `src/agent.rs` + `src/openai.rs`
та довести тестами і smoke. Візуальний еталон — `MK-Harness/design-prototype.html`.

## Правила гри (обов'язково читати першопочатково)
1. Виконуй кроки F0→F8 **послідовно**. Кожен крок: реалізація → перевірка (доказ) → commit.
2. Commit після кроку: `git add -A && git -c user.email=pi@local -c user.name=pi commit -m "v4: <крок>"`.
3. Файли >100 рядків пиши частинами: `write part1/part2` → `cat part1 part2 > file && rm part1 part2`.
4. **Анти-цикл**: однаковий виклик упав двічі → зупинись, постав крокові позначку `[FAIL: причина]`,
   йди до наступного. Не роби третій раз те саме.
5. Після кожного кроку онови секцію «Стан v4» (позначка + доказ одним рядком).
6. Старт: `cd MK-Harness && cargo test` мусить бути зеленим (25 lib + 1 integration). Якщо червоне — спочатку лагодь.
7. Якщо під час кроку GUI впав на smoke — чини одразу, не відкладай.
8. Мова коментарів/повідомлень — українська. Шляхи — відносні (`MK-Harness/...`).
9. Не ломай публічні API, які вже є (AgentEvent, ChatFn, Config-міграція). Нові поля — з дефолтами.

## F0. Підготовка (10 хв)
- [ ] `cargo test` зелений; `git status` чистий; записати HEAD.
- Доказ: `cargo test 2>&1 | tail -3` → «25 passed; 0 failed» + «1 passed».

## F1. Залишки v3 (15 хв)
- [ ] Крок 10: додати feature `markdown` до `egui_extras` у Cargo.toml; рендерити markdown
      в асистент-баблах (код-блоки моноширинно); помилки/ретаї — червоним.
- [ ] Крок 11 (залишок): тул-виклики групувати в `egui::CollapsingHeader` «🔧 виклики тулів»;
      **Ctrl+Enter** → Комплексна робота; **Esc** → очистити ввід.
- Доказ: `cargo check` чистий + `cargo test` зелений + smoke (exe запускається).

## F2. Події (івенти) (30 хв)
- `src/gui.rs`: стан `events: Vec<Ev{ ts: String, kind: EvKind, text: String }>`,
  `EvKind = Tool | Plan | Error | Quality` (кольори: blue/yellow/red/green).
- Мапінг: кожен `AgentEvent` → запис в events (Delta не пишемо, ToolCall/ToolResult/Progress/
  Compacted/Error — пишемо). Час — локальний `HH:MM`.
- Права панель: вкладки «📋 План | 📡 Події | 🧩 Скайли» (стан `tab: u8`); вкладка Події —
  список з крапкою-кольором + час + текст, автопрокрутка вниз, ліміт 200 записів.
- Доказ: `cargo check` + smoke: прогнати один тур → у вкладці Події з'явились записи тулів.

## F3. Панель плану (60 хв)
- `src/agent.rs`:
  - `PlanStep { id: u32, icon: String, title: String, sub: String, status: PlanStatus, why: String, variants: Vec<PlanVariant> }`,
    `PlanStatus = Done | Active | Pending | Cond`, `PlanVariant { label: String, rec: bool, chosen: bool }`.
  - Tool `plan_update(json)`: агент додає/оновлює/активує кроки (action: add|status|variants|skip);
    повертає новий план у tool-результат; GUI слухає ці події.
  - Tool `plan_variants(json)`: крок + масив варіантів (label, rec) — юзер обирає, обране
    повертається агенту як tool-результат.
- `src/gui.rs`: права панель `SidePanel::right()` з вкладкою «📋 План»:
  - список кроків: іконка + назва + статус (✓ / спінер-текст «⏳» / «…»); поточний — зелена рамка;
  - клік по кроку → розкриття: `why` + варіанти (радіо-рядки, клік = вибір) + кнопка
    «→ перейти до виконання» = прокрутка чата до відповідного tool-рядка + тимчасова зелена підсвітка;
  - зворотна синхронізація: клік по tool-рядку в чаті → підсвітити відповідний крок плану;
  - внизу: `TextEdit::singleline` «＋ Напиши, що додати до плану…» + Enter → новий Pending-крок.
- Доказ: юніт-тест парсингу `plan_update` (add/status/variants) + smoke (кроки видно, вибір працює).

## F4. Прогрес задачі + ETA (20 хв)
- `src/gui.rs`: `task: TaskState { done: u32, total: u32, t0: Instant }`;
  ETA = середній час кроку × залишок; оновлюється з подій плану (done/total).
- Топбар: тонкий `egui::ProgressBar::new(fraction).desired_fraction`-подібна смужка (3px, зелений→жовтий)
  + чип «⏱ <минуло> · лишилось ~<ETA>» (tooltip: крок N з M).
- Доказ: `cargo check` + smoke: після 2 тул-результатів смужка росте, ETA не нульова.

## F5. Цикл якості (Loop) (30 хв)
- `src/gui.rs`: `qloop: Option<QLoop { preset: usize, iter: u8, max: u8, scores: Vec<i32> }>`;
  константні пресети:
  1. «Ти впевнений, що цей код не просто накиданий як попало? Він якісний, структурований,
     простий і зрозумілий людині?»
  2. «Перевір код з іншої точки зору — ніби ти ревьюїш колегі.»
  3. «Знайди найслабше місце і спрости код до мінімуму.»
  4. «🛑 Досить — результат уже добрий» (дія: стоп циклу).
- Кнопка «🔁 Якість» у нижній панелі → popup зі списком пресетів + лічильник «ітерація N/3»
  + тренд оцінок «62 → 84 ↑» (зелений, якщо ріст).
- Кожна ітерація: пресет-текст як user-message в історію; агент відповідь містить `SCORE:<n>`
  (або tool `quality_score {score}`) — парсер витягує число; після N ітерацій або score ≥ 90 — стоп.
- Доказ: юніт-тест парсингу `SCORE:<n>` + smoke (кнопка відкриває popup, ітерація надсилається).

## F6. Logprobs-Driven Harness (анти-галюцинації) (45 хв)
- `src/config.rs`: `ApiSettings.logprobs: bool` (дефолт false), `ent_threshold: u8` (дефолт 35).
- `src/openai.rs`: коли `logprobs=true` — додавати `"logprobs": true` у тіло запаса;
  парсити per-token logprob зі SSE-дельт; `confidence = exp(logprob)` → `ent_pct = 100*(1-confidence)`.
- Логіка stop→fact→continue (в воркері/gui):
  1. бачимо ent_pct > порога під час стріму → зупиняємо читання SSE (прапорець `abort`);
  2. запускаємо інтроспекцію: `tools::run("grep", <підозрілий токен/патерн>)` + читання сигнатур;
  3. формуємо факт-рядок («знайдено X у file:line» або «не знайдено, fuzzy: Y»);
  4. перевідправляємо чат з префіксом згенерованого + факт у системну нотатку → продовження.
- GUI: чекбокс «🎯 Logprobs-сканування» + слайдер порогу (10–90) у налаштуваннях;
  статус-чип «🎯 поріг: X%»; у чаті — картка `.autofact`-події (жовта підкріслена → зелена картка факту).
- Доказ: юніт-тест `ent_pct` (logprob -0.34 → ~29%) + інтеграційний з мок-SSE що містить logprobs.

## F7. Скайли + пам'ять + Manual/Auto (60 хв)
- `src/config.rs`: `mode: Mode = Auto`, `ask_access: bool`, `ask_skill: bool`,
  `system_prompts: Vec<String>` (список системних промптів проєкту). Міграція дефолтами.
- Папки:
  - глобальні скайли: `%APPDATA%/MK-Harness/skills/<name>/SKILL.md` (+ scripts/);
  - проєктні: `.mk/memory/*.md` (RAG-нотатки), `.mk/skills/<name>/SKILL.md` (+ scripts/).
- Тули агента:
  - `skill_create { name, md, scripts? }` — Auto: пише файли одразу; Manual: GUI-діалог «дозволити?»
    (так/ні) перед записом; у вкладці Скайли з'являється як пропозиція (пунктирна рамка «＋ Додати»);
  - `memory_write { file, note }` — агент пише структуровані висновки в `.mk/memory/`;
    наступні сесії читають тільки потрібне (менше токенів).
- GUI вкладка «🧩 Скайли»: сегмент Manual/Auto (перемикає `mode`); секції:
  🌍 глобальні скайли (встановлені + пропозиції агента), 📁 локальні `.mk/skills/` (змінити),
  🧠 пам'ять `.mk/memory/` (файли, «відкрити»), «＋ Системний промпт» (додати у список).
- Доказ: юніт-тести (міграція mode/ask_*, створення скайла в Auto, запис memory) + smoke.

## F8. Фінал (20 хв)
- [ ] `cargo test --release` → 0 failed (нові тести: plan_update, SCORE, ent_pct, skills/memory).
- [ ] `cargo build --release`; smoke: `./target/release/mk-harness.exe` (PID + ~RAM), усе відкривається.
- [ ] Оновити «Стан v4» нижче; commit «v4: фінал».
- Доказ: вивід тестів + `ls -la target/release/mk-harness.exe` + tasklist.

## F9. «⚙ Комплексна робота» — повний цикл розробки (45 хв)
- Модальне вікно (у прототипі — `.cmx-back/.cmx`): задача (з композера), **два режими**:
  - **Звичайний** — працює поки план не покритий на 100% (усі кроки + перевірки якості);
  - **По часу** — спершу вказується час; якщо задача завершилась раніше — **хвіст часу
    заповнюється проміжними корисними задачами**: якість, тестування (edge/стрес),
    стабільність, аналіз конкурентів, маркетинг, повне документування проєкту;
    результати → окрема папка `docs/improvements/`.
- Пайплайн 5 стадій зі статусами: 📋 План → ⚡ Виконання → ✅ Перевірка → 🔁 Якість → 🚀 Реліз;
  прогрес-смужка; провал Перевірки → повернення до Виконання;
  фінальна картка «Релізний результат: 100%» (тести N/N, якість, exe, commit, час).
- У GUI: кнопка відкриває модалку з сегментом режимів; «▶ Запустити цикл» → `run_complex`
  з чергою задач (основні + fill-задачі при почасному режимі); Esc/«⏹ Стоп» — закрити;
  події — у вкладку «📡 Події».
- Доказ: `cargo check` + smoke (режими перемикаються, fill-секція видима в почасному,
  цикл проходить, картка 100%).

## F10. «🤖 Покращення по ідеях ШІ» (25 хв)
- Кнопка в композері → модалка аналізу: ШІ проводить аналіз конкурентів (що в них є,
  чого критично бракує), маркетинг, стабільність → список ідей з оцінкою впливу
  (🔴 високий / 🟡 середній / 🟢 низький).
- Кожна ідея: клік = вибір (підсвітка), «＋ у план» = додати в план поточної сесії;
  «▶ Виконати обране (N)» = черга задач у комплексну роботу.
- Доказ: `cargo check` + smoke (модалка, вибір ідей, додавання в план).

## F11. «🌐 Тільки перевірена інформація» — верифікація в інтернеті (25 хв)
- Тул `web_fetch { url }` через ureq (вже в залежностях): GET + текст; агент зобов'язаний
  цитувати джерело+час для фактів. Режим `verify_mode: bool` (дефолт true):
  кожен факт-твердження → curl → знайдено/не знайдено → картка вердикту
  (запит / знайдено / джерело / час / ✔підтверджено або ⚠ неперевірено).
- GUI: чекбокс у налаштуваннях + кнопка-перемикач «🌐 Перевірена» у композері +
  чип «🌐 верифікація: УВІМК/ВИМК» у статус-рядку; бейджі «✔ перевірено / ⚠ неперевірено»
  на повідомленнях; події верифікації у вкладці «📡 Події».
- Доказ: юніт-тест web_fetch (curl з таймаутом) + smoke (перемикач, чип, бейджі).

# Стан v4 (заповнювати під час виконання)
- [ ] F0 підготовка —
- [ ] F1 залишки v3 (markdown, CollapsingHeader, Ctrl+Enter/Esc) —
- [ ] F2 події —
- [ ] F3 панель плану (plan_update/plan_variants, вибір,+jump, add-input) —
- [ ] F4 прогрес + ETA —
- [ ] F5 цикл якості —
- [ ] F6 logprobs-харнес —
- [ ] F7 скайли/пам'ять/режими —
- [ ] F8 фінал —
- [ ] F9 комплексна робота (повний цикл, режими, fill-хвіст) —
- [ ] F10 покращення по ідеях ШІ —
- [ ] F11 верифікація в інтернеті —

# Фінальний звіт (заповнити в кінці)
- Статус кроків: F0..F8 — DONE/FAIL + commit-хеши.
- Тести: скільки passed/failed; exe: розмір; smoke: PID/RAM.
- Що пропущено і чому; що варто зробити наступною сесією.
