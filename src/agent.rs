use crate::config::Config;
use crate::mcp::McpConnection;
use crate::openai::{self, Message, ToolCall};
use serde_json::Value;
use std::time::{Duration, Instant};

/// Події для GUI-відображення під час виконання.
#[derive(Clone, Debug)]
pub enum AgentEvent {
    Status(String),
    ToolStart(String, String),
    ToolDone(String, String),
    Assistant(String),
    /// Контекст стиснено: було повідомлень — стало менше.
    Compacted(usize),
    /// Прогрес комплексної роботи (раунд без фіналу).
    Progress(String),
    Done,
    ComplexDone,
    /// Фінальна історія сесії — GUI зберігає її в конфіг.
    HistorySync(Vec<Message>),
    /// Часткова відповідь у реальному часі (стрімінг).
    Delta(String),
    Error(String),
}

type ChatFn<'a> = &'a dyn for<'x> Fn(
    &openai::ChatTarget<'x>,
    &[Message],
    Option<Vec<openai::ToolDef>>,
) -> Result<(String, Vec<ToolCall>), String>;

struct McpTool {
    conn_idx: usize,
    original_name: String,
}

/// Виконати один tool-виклик: вбудований або MCP.
fn execute_call(call: &ToolCall, mcp: &mut [Option<McpConnection>], mcp_map: &[(String, McpTool)]) -> String {
    // спочатку вбудовані
    if matches!(call.name.as_str(), "bash" | "read" | "write" | "edit" | "ls" | "grep") {
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| serde_json::json!({}));
        return crate::tools::run(&call.name, &args);
    }
    // потім MCP: "prefix__name"
    if let Some((_, m)) = mcp_map.iter().find(|(prefixed, _)| *prefixed == call.name) {
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(Some(conn)) = mcp.get_mut(m.conn_idx) {
            return match conn.call_tool(&m.original_name, args) {
                Ok(text) => text,
                Err(e) => format!("MCP-помилка: {e}"),
            };
        }
        return "MCP-з'єднання втрачено".into();
    }
    format!("тул '{}' не знайдено", call.name)
}

/// Підготувати списки тулів: вбудовані + MCP (spawn + tools/list).
fn prepare_tools(
    cfg: &Config,
    on_event: &mut dyn FnMut(AgentEvent),
) -> (
    Vec<openai::ToolDef>,
    Vec<Option<McpConnection>>,
    Vec<(String, McpTool)>,
) {
    let builtins: Vec<(&str, &str, Value)> = crate::tools::builtin_defs();
    let mut defs = openai::tool_defs(&builtins);
    let mut conns: Vec<Option<McpConnection>> = Vec::new();
    let mut map: Vec<(String, McpTool)> = Vec::new();
    for (i, server) in cfg.mcp_servers.iter().enumerate() {
        if !server.enabled {
            // лишаємо None-слот, щоб індекси conns збігалися з mcp_servers
            conns.push(None);
            continue;
        }
        on_event(AgentEvent::Status(format!("MCP: запускаю '{}'…", server.name)));
        match McpConnection::spawn(server) {
            Ok(mut conn) => {
                let prefix = format!("{}__", server.name);
                match conn.list_tools(&prefix) {
                    Ok(tools) => {
                        for (prefixed, original, schema) in tools {
                            let name: &'static str = Box::leak(prefixed.clone().into_boxed_str());
                            let desc: &'static str = Box::leak(
                                format!("MCP-тул сервера '{}'", server.name).into_boxed_str(),
                            );
                            defs.push(openai::ToolDef {
                                kind: "function".into(),
                                function: openai::ToolFnDef { name, description: desc, parameters: schema },
                            });
                            map.push((
                                prefixed,
                                McpTool { conn_idx: i, original_name: original },
                            ));
                        }
                    }
                    Err(e) => on_event(AgentEvent::Status(format!("MCP '{}': {e}", server.name))),
                }
                conns.push(Some(conn));
            }
            Err(e) => {
                on_event(AgentEvent::Status(e));
                conns.push(None);
            }
        }
    }
    (defs, conns, map)
}

/// Повний агентський цикл. `history` мутується (додається user/assistant/tool).
/// `chat_fn` — для тестів можна підставити скриптовану модель.
pub fn run_turn(
    t: &openai::ChatTarget,
    cfg: &Config,
    history: &mut Vec<Message>,
    user_input: &str,
    images: &[String],
    chat_fn: ChatFn,
    on_event: &mut dyn FnMut(AgentEvent),
) -> Result<(), String> {
    let user_msg = if images.is_empty() {
        Message::user(user_input)
    } else {
        let urls: Vec<String> = images.iter().filter_map(|p| openai::image_data_url(p)).collect();
        Message::user_media(user_input, &urls)
    };
    history.push(user_msg);
    let (defs, mut conns, map) = prepare_tools(cfg, on_event);
    let defs = if defs.is_empty() { None } else { Some(defs) };

    for step in 0..cfg.max_steps.max(1) {
        on_event(AgentEvent::Status(format!("Крок {step}: генерую…")));
        let (content, calls) = chat_fn(t, history, defs.clone())?;

        if calls.is_empty() {
            if !content.trim().is_empty() {
                on_event(AgentEvent::Assistant(content.clone()));
                history.push(Message::assistant(&content, None));
            }
            on_event(AgentEvent::Done);
            return Ok(());
        }

        // зберегти assistant-повідомлення з tool_calls
        let tool_calls: Vec<openai::ToolCallMsg> = calls
            .iter()
            .map(|c| openai::ToolCallMsg {
                id: c.id.clone(),
                kind: "function".into(),
                function: openai::FunctionCall { name: c.name.clone(), arguments: c.arguments.clone() },
            })
            .collect();
        history.push(Message {
            role: "assistant".into(),
            content: content.into(),
            tool_calls: Some(tool_calls),
            tool_call_id: None,
        });

        for call in &calls {
            on_event(AgentEvent::ToolStart(call.name.clone(), call.arguments.clone()));
            let out = execute_call(call, &mut conns, &map);
            on_event(AgentEvent::ToolDone(call.name.clone(), out.clone()));
            history.push(Message::tool(&call.id, &out));
            // маркер зображення → одразу додаємо його в модель як image_url частину
            if let Some(rest) = out.strip_prefix("[MEDIA:") {
                if let Some(path) = rest.split(']').next() {
                    if let Some(url) = openai::image_data_url(path) {
                        history.push(Message::user_media(
                            &format!("[зображення додано: {path}]"),
                            &[url],
                        ));
                    }
                }
            }
        }
    }
    on_event(AgentEvent::Error(format!("Ліміт кроків {} вичерпано", cfg.max_steps)));
    Ok(())
}

/// Стандартний запуск з мережевим чатом.
pub fn run_turn_net(
    t: &openai::ChatTarget,
    cfg: &Config,
    history: &mut Vec<Message>,
    user_input: &str,
    images: &[String],
    on_event: &mut dyn FnMut(AgentEvent),
) -> Result<(), String> {
    let mut chat = |t: &openai::ChatTarget, m: &[Message], tools: Option<Vec<openai::ToolDef>>| {
        openai::stream_chat(t, m, tools, None)
    };
    run_turn(t, cfg, history, user_input, images, &chat, on_event)
}

/// Системний промпт + стислі MCP-інструкції (енергія токенів).
pub fn build_system(cfg: &Config) -> String {
    let mut s = crate::tools::system_prompt();
    if !cfg.mcp_servers.is_empty() {
        s.push_str("\nДодаткові MCP-тули мають префікс `ім'ясервера__`. Використовуй їх, коли доречно.\n");
    }
    s
}

/// Пам'ять контексту: стискати, коли текст перевищує цей поріг (символів).
pub const CHAR_THRESHOLD: usize = 6000;
/// Скільки останніх повідомлень тримати після стиснення.
pub const KEEP_TAIL: usize = 4;

/// Стиснення контексту: старе → один абстракт-підсумок від моделі.
/// Залишає system + підсумок + хвіст.
pub fn compact_history(
    t: &openai::ChatTarget,
    history: &mut Vec<Message>,
    chat_fn: ChatFn,
    on_event: &mut dyn FnMut(AgentEvent),
) -> Result<usize, String> {
    if history.len() <= KEEP_TAIL + 1 {
        return Ok(0);
    }
    let split = history.len() - KEEP_TAIL;
    let mut transcript = String::new();
    for m in &history[..split] {
        transcript.push_str(&format!("[{}] {}\n", m.role, m.content.as_text()));
    }
    let prompt = vec![
        Message::system(
            "Стисни історію в один щільний абзац (українською). \
             Збережи: ціль, ухвалені рішення, створені/змінені файли, результаті, наступні кроки.",
        ),
        Message::user(&transcript),
    ];
    let (summary, _) = chat_fn(t, &prompt, None)?;
    let system = history[0].clone();
    let mut new = vec![
        system,
        Message::assistant(&format!("[Стисла історія] {}", summary.trim()), None),
    ];
    new.extend_from_slice(&history[split..]);
    let removed = split;
    *history = new;
    on_event(AgentEvent::Compacted(removed));
    Ok(removed)
}

/// «Комплексна робота»: виконати задачу до ідеалу.
/// - кожен раунд: run_turn з задачею/продовженням;
/// - автокомпресія контексту за CHAR_THRESHOLD;
/// - рефлексія після раунду: чи DONE; інакше — новий раунд;
/// - `deadline`: Some(t) — працювати не довше t (потім зупинка із ComplexDone);
/// - запобіжник: не більше 10 раундів.
pub fn run_complex(
    t: &openai::ChatTarget,
    cfg: &Config,
    history: &mut Vec<Message>,
    task: &str,
    images: &[String],
    deadline: Option<Duration>,
    chat_fn: ChatFn,
    on_event: &mut dyn FnMut(AgentEvent),
) -> Result<(), String> {
    let start = Instant::now();
    const MAX_ROUNDS: u32 = 10;
    for round in 0..MAX_ROUNDS {
        if let Some(d) = deadline {
            if start.elapsed() >= d {
                on_event(AgentEvent::Progress(format!(
                    "Часовий бюджет {d:?} вичерпано — зупинка на раунді {round}."
                )));
                break;
            }
        }
        // стискання контексту, якщо роздувся
        let chars: usize = history.iter().map(|m| m.content.as_text().len()).sum();
        if chars > CHAR_THRESHOLD {
            on_event(AgentEvent::Status("Комплексна: контекст завеликий — стискаю…".into()));
            compact_history(t, history, chat_fn, on_event)?;
        }
        let user_input = if round == 0 {
            task.to_string()
        } else {
            let left = deadline
                .map(|d| {
                    let rem = d.saturating_sub(start.elapsed());
                    format!(" (залишок бюджету: {}с)", rem.as_secs())
                })
                .unwrap_or_default();
            format!(
                "Продовж і доведи роботу до ідеалу. Перевір файл/результат, \
                 виправ помилки, не зупиняйся завгодно. Завдання: {task}{left}"
            )
        };
        on_event(AgentEvent::Progress(format!("Комплексна робота: раунд {}", round + 1)));
        run_turn(t, cfg, history, &user_input, images, chat_fn, on_event)?;

        // рефлексія: чи завершено?
        let reflect = vec![
            Message::system("Контролер якості. Відповідай ТІЛЬКИ одним словом DONE (все готово і перевірено) або коротко, що лишилось."),
            Message::user(&format!("Завдання: {task}. Останні відповіді асистента: {}", tail_text(history, 3))),
        ];
        let (answer, _) = chat_fn(t, &reflect, None)?;
        if answer.trim().to_uppercase().starts_with("DONE") {
            break;
        }
        on_event(AgentEvent::Progress(format!("Ще не готово: {}", answer.trim())));
    }
    on_event(AgentEvent::ComplexDone);
    Ok(())
}

/// Останні n текстів історії (для рефлексії).
fn tail_text(history: &[Message], n: usize) -> String {
    history
        .iter()
        .rev()
        .take(n)
        .map(|m| m.content.as_text())
        .collect::<Vec<_>>()
        .join("\n---\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_runs_tools_then_finishes() {
        let cfg = Config { max_steps: 5, ..Default::default() };
        let mut history = vec![Message::system("s")];
        let chat = scripted(vec![
            (
                String::new(),
                vec![ToolCall {
                    id: "c1".into(),
                    name: "write".into(),
                    arguments: r#"{"path":"mk_test_agent.txt","content":"ok"}"#.into(),
                }],
            ),
            (String::from("готово"), vec![]),
        ]);
        let api = cfg.api.clone();
        let target = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Medium };
        let mut events = Vec::new();
        run_turn(&target, &cfg, &mut history, "зроби файл", &[], &chat, &mut |e| events.push(e)).unwrap();

        // історія: system + user + assistant(tool_calls) + tool + assistant
        assert_eq!(history.len(), 5);
        assert_eq!(history[3].role, "tool");
        assert!(history[2].tool_calls.is_some());
        assert!(std::path::Path::new("mk_test_agent.txt").exists());
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Assistant(t) if t == "готово")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Done)));
        std::fs::remove_file("mk_test_agent.txt").ok();
    }

    #[test]
    fn step_limit_reports_error() {
        let cfg = Config { max_steps: 2, ..Default::default() };
        let mut history = Vec::new();
        let script = std::cell::RefCell::new(std::collections::VecDeque::from(vec![
            (
                String::new(),
                vec![ToolCall { id: "a".into(), name: "ls".into(), arguments: "{}".into() }],
            ),
            (
                String::new(),
                vec![ToolCall { id: "b".into(), name: "ls".into(), arguments: "{}".into() }],
            ),
        ]));
        let chat = move |_t: &openai::ChatTarget, _m: &[Message], _tools| {
            script.borrow_mut().pop_front().ok_or("скрипт закінчився".to_string())
        };
        let api = cfg.api.clone();
        let target = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Medium };
        let mut events = Vec::new();
        run_turn(&target, &cfg, &mut history, "x", &[], &chat, &mut |e| events.push(e)).unwrap();
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Error(_))));
    }

    #[test]
    fn unknown_tool_returns_message() {
        let mut conns: Vec<Option<McpConnection>> = vec![];
        let map: Vec<(String, McpTool)> = vec![];
        let call = ToolCall { id: "x".into(), name: "nonexistent".into(), arguments: "{}".into() };
        let out = execute_call(&call, &mut conns, &map);
        assert!(out.contains("не знайдено"));
    }

    #[test]
    fn read_image_attaches_media_to_history() {
        let cfg = Config { max_steps: 4, ..Default::default() };
        let img = std::env::temp_dir().join("mk_harness_agent_pic.png");
        std::fs::write(&img, b"fakepng").unwrap();
        let mut history = Vec::new();
        let script = std::cell::RefCell::new(std::collections::VecDeque::from(vec![
            (
                String::new(),
                vec![ToolCall {
                    id: "r1".into(),
                    name: "read".into(),
                    arguments: serde_json::json!({ "path": img.to_str().unwrap() }).to_string(),
                }],
            ),
            (String::from("бачу картинку"), vec![]),
        ]));
        let chat = move |_t: &openai::ChatTarget, _m: &[Message], _tools| {
            script.borrow_mut().pop_front().ok_or("скрипт закінчився".to_string())
        };
        let api = cfg.api.clone();
        let target = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Medium };
        run_turn(&target, &cfg, &mut history, "подивись", &[], &chat, &mut |_| {}).unwrap();
        // user + assistant(tool_calls) + tool + user(media) + assistant
        assert_eq!(history.len(), 5);
        let media = &history[3];
        assert_eq!(media.role, "user");
        assert_eq!(media.content.image_count(), 1);
        std::fs::remove_file(&img).ok();
    }

    fn scripted(responses: Vec<(String, Vec<ToolCall>)>) -> impl Fn(&openai::ChatTarget, &[Message], Option<Vec<openai::ToolDef>>) -> Result<(String, Vec<ToolCall>), String> {
        let script = std::cell::RefCell::new(std::collections::VecDeque::from(responses));
        move |_t: &openai::ChatTarget, _m: &[Message], _tools| {
            script.borrow_mut().pop_front().ok_or("скрипт закінчився".to_string())
        }
    }

    #[test]
    fn run_turn_streams_and_finishes() {
        // Дельта-шматки емітує wrapper у GUI (він же викликає stream_chat з колбеком);
        // тут перевіряємо, що run_turn коректно доводить історію до фіналу.
        let cfg = Config::default();
        let chat = scripted(vec![("фінал".to_string(), vec![])]);
        let api = cfg.api.clone();
        let target = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::None };
        let mut history = vec![Message::system("s")];
        let mut events = Vec::new();
        run_turn(&target, &cfg, &mut history, "привіт", &[], &chat, &mut |e| events.push(e)).unwrap();
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Done)));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Assistant(t) if t == "фінал")));
    }

    #[test]
    fn compact_history_replaces_old_with_summary() {
        let mut history = vec![Message::system("s")];
        for i in 0..8 {
            history.push(Message::user(&format!(" msg {i} ")));
            history.push(Message::assistant(&format!(" ans {i} "), None));
        }
        let before = history.len();
        let mut chat = scripted(vec![("ЦІЛЬ: зробити X; файли: a.txt".into(), vec![])]);
        let mut events = Vec::new();
        let removed = {
            let api = Config::default().api;
            let t = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Medium };
            compact_history(&t, &mut history, &chat, &mut |e| events.push(e)).unwrap()
        };
        assert!(removed > 0);
        assert!(history[1].content.as_text().starts_with("[Стисла історія]"));
        assert!(history[1].content.as_text().contains("ЦІЛЬ"));
        assert!(history.len() < before);
        assert!(matches!(events[0], AgentEvent::Compacted(_)));
    }

    #[test]
    fn run_complex_finishes_on_done_reflection() {
        let cfg = Config { max_steps: 5, ..Default::default() };
        let mut history = vec![Message::system("s")];
        // раунд 1: tool-виклик + фінальна відповідь; рефлексія: DONE
        let mut chat = scripted(vec![
            (
                String::new(),
                vec![ToolCall { id: "w".into(), name: "write".into(), arguments: r#"{"path":"mk_test_complex.txt","content":"v"}"#.into() }],
            ),
            ("зробив".into(), vec![]),
            ("DONE".into(), vec![]),
        ]);
        let api = cfg.api.clone();
        let t = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Medium };
        let mut events = Vec::new();
        run_complex(&t, &cfg, &mut history, "зроби файл", &[], None, &chat, &mut |e| events.push(e)).unwrap();
        assert!(std::path::Path::new("mk_test_complex.txt").exists());
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ComplexDone)));
        // рівно один раунд: жодного «Ще не готово»-продовження
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::Progress(s) if s.contains("готово"))));
        std::fs::remove_file("mk_test_complex.txt").ok();
    }

    #[test]
    fn run_complex_respects_deadline() {
        let cfg = Config { max_steps: 5, ..Default::default() };
        let mut history = vec![Message::system("s")];
        // раунд 1 виконується, потім бюджет 0-(ms) → зупинка до рефлексії
        let mut chat = scripted(vec![
            ("зробив".into(), vec![]),
            ("DONE".into(), vec![]),
        ]);
        let api = cfg.api.clone();
        let t = openai::ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Medium };
        let mut events = Vec::new();
        // deadline=0 → одразу після першого run_complex-перевірки elapsed>=0 на 2-му раунді
        run_complex(&t, &cfg, &mut history, "завдання", &[], Some(Duration::ZERO), &chat, &mut |e| events.push(e)).unwrap();
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Progress(_))));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ComplexDone)));
    }
}
