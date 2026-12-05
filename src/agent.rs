use crate::config::Config;
use crate::mcp::McpConnection;
use crate::openai::{self, Message, ToolCall};
use serde_json::Value;

/// Події для GUI-відображення під час виконання.
#[derive(Clone, Debug)]
pub enum AgentEvent {
    Status(String),
    ToolStart(String, String),
    ToolDone(String, String),
    Assistant(String),
    Done,
    Error(String),
}

type ChatFn<'a> = &'a dyn Fn(&Config, &[Message], Option<Vec<openai::ToolDef>>) -> Result<(String, Vec<ToolCall>), String>;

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
                                kind: "function",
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
    cfg: &Config,
    history: &mut Vec<Message>,
    user_input: &str,
    chat_fn: ChatFn,
    on_event: &mut dyn FnMut(AgentEvent),
) -> Result<(), String> {
    history.push(Message::user(user_input));
    let (defs, mut conns, map) = prepare_tools(cfg, on_event);
    let defs = if defs.is_empty() { None } else { Some(defs) };

    for step in 0..cfg.max_steps.max(1) {
        on_event(AgentEvent::Status(format!("Крок {step}: генерую…")));
        let (content, calls) = chat_fn(cfg, history, defs.clone())?;

        if calls.is_empty() {
            if !content.trim().is_empty() {
                on_event(AgentEvent::Assistant(content.clone()));
                history.push(Message {
                    role: "assistant",
                    content,
                    tool_calls: None,
                    tool_call_id: None,
                });
            }
            on_event(AgentEvent::Done);
            return Ok(());
        }

        // зберегти assistant-повідомлення з tool_calls
        let tool_calls: Vec<openai::ToolCallMsg> = calls
            .iter()
            .map(|c| openai::ToolCallMsg {
                id: c.id.clone(),
                kind: "function",
                function: openai::FunctionCall { name: c.name.clone(), arguments: c.arguments.clone() },
            })
            .collect();
        history.push(Message {
            role: "assistant",
            content,
            tool_calls: Some(tool_calls),
            tool_call_id: None,
        });

        for call in &calls {
            on_event(AgentEvent::ToolStart(call.name.clone(), call.arguments.clone()));
            let out = execute_call(call, &mut conns, &map);
            on_event(AgentEvent::ToolDone(call.name.clone(), out.clone()));
            history.push(Message::tool(&call.id, &out));
        }
    }
    on_event(AgentEvent::Error(format!("Ліміт кроків {} вичерпано", cfg.max_steps)));
    Ok(())
}

/// Стандартний запуск з мережевим чатом.
pub fn run_turn_net(
    cfg: &Config,
    history: &mut Vec<Message>,
    user_input: &str,
    on_event: &mut dyn FnMut(AgentEvent),
) -> Result<(), String> {
    run_turn(cfg, history, user_input, &openai::stream_chat, on_event)
}

/// Системний промпт + стислі MCP-інструкції (енергія токенів).
pub fn build_system(cfg: &Config) -> String {
    let mut s = crate::tools::system_prompt();
    if !cfg.mcp_servers.is_empty() {
        s.push_str("\nДодаткові MCP-тули мають префікс `ім'ясервера__`. Використовуй їх, коли доречно.\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_runs_tools_then_finishes() {
        let cfg = Config { max_steps: 5, ..Default::default() };
        let mut history = vec![Message::system("s")];
        let chat = {
            let script = std::cell::RefCell::new(std::collections::VecDeque::from(vec![
                (
                    String::new(),
                    vec![ToolCall {
                        id: "c1".into(),
                        name: "write".into(),
                        arguments: r#"{"path":"mk_test_agent.txt","content":"ok"}"#.into(),
                    }],
                ),
                (String::from("готово"), vec![]),
            ]));
            move |_c: &Config, _m: &[Message], _t| {
                script.borrow_mut().pop_front().ok_or("скрипт закінчився".to_string())
            }
        };
        let mut events = Vec::new();
        run_turn(&cfg, &mut history, "зроби файл", &chat, &mut |e| events.push(e)).unwrap();

        // історія: system + user + assistant(tool_calls) + tool + assistant
        assert_eq!(history.len(), 5);
        assert!(matches!(history[3].role, "tool"));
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
        let chat = move |_c: &Config, _m: &[Message], _t| {
            script.borrow_mut().pop_front().ok_or("скрипт закінчився".to_string())
        };
        let mut events = Vec::new();
        run_turn(&cfg, &mut history, "x", &chat, &mut |e| events.push(e)).unwrap();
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
}
