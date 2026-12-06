//! MCP stdio-клієнт + пул постійних з'єднань (сервери живуть між ходами
//! і вбиваються при закритті/вимкненні — без витоку процесів).
use crate::config::McpServer;
use crate::openai::ToolDef;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Тайм-аут handshake і tools/list.
const INIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Тайм-аут одного виклику тула.
const CALL_TIMEOUT: Duration = Duration::from_secs(180);

/// Одне повідомлення JSON-RPC, прочитане зі стандартного виводу сервера.
#[derive(Debug)]
pub struct RpcMessage(pub Value);

/// Кадрування: MCP stdio = JSON-RPC 2.0, одне повідомлення на рядок.
pub fn encode(msg: &Value) -> String {
    let mut s = serde_json::to_string(msg).unwrap();
    s.push('\n');
    s
}

/// Декодувати рядок у JSON; notifications → None.
pub fn decode(line: &str) -> Option<RpcMessage> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("method").is_some() && v.get("id").is_none() {
        return None;
    }
    Some(RpcMessage(v))
}

/// Інструмент MCP-сервера.
#[derive(Clone, Debug)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

pub struct McpConnection {
    child: Option<Child>,
    stdin: Box<dyn Write + Send>,
    /// Повідомлення від окремого потоку-читача (None — сервер закрив stdout).
    rx: mpsc::Receiver<Option<Value>>,
    next_id: i64,
}

/// Команда запуску: на Windows npx/uvx/… — це .cmd, тож без розширення .exe йдемо через cmd /c.
fn server_command(server: &McpServer) -> Command {
    #[cfg(windows)]
    {
        let c = server.command.to_ascii_lowercase();
        if !c.ends_with(".exe") && !c.contains('\\') && !c.contains('/') && c != "cmd" {
            let mut cmd = Command::new("cmd.exe");
            cmd.arg("/D").arg("/C").arg(&server.command).args(&server.args);
            return cmd;
        }
    }
    let mut cmd = Command::new(&server.command);
    cmd.args(&server.args);
    cmd
}

impl McpConnection {
    /// Запустити сервер (без вікна консолі) і зробити handshake `initialize`.
    pub fn spawn(server: &McpServer) -> Result<McpConnection, String> {
        let mut cmd = server_command(server);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::tools::CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| lf!("failed to start '{}': {e}", "не вдалося запустити '{}': {e}", server.command))?;
        let stdin = child.stdin.take().ok_or(l!("no stdin", "немає stdin"))?;
        let stdout = child.stdout.take().ok_or(l!("no stdout", "немає stdout"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("mcp-reader".into())
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match r.read_line(&mut line) {
                        Ok(0) | Err(_) => {
                            let _ = tx.send(None);
                            break;
                        }
                        Ok(_) => {
                            if let Some(RpcMessage(v)) = decode(&line) {
                                if tx.send(Some(v)).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let mut conn = McpConnection { child: Some(child), stdin: Box::new(stdin), rx, next_id: 1 };
        let init = conn.request_with(
            INIT_TIMEOUT,
            None,
            
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "mk-harness", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        if !init.is_object() {
            return Err(l!("initialize returned an unexpected format", "initialize повернув дивний формат").into());
        }
        conn.notify("notifications/initialized", json!({}))?;
        Ok(conn)
    }

    /// Чекати відповідь з потрібним id: з тайм-аутом і перевіркою «Стоп».
    fn read_message(&mut self, id: i64, timeout: Duration, cancel: Option<&AtomicBool>) -> Result<Value, String> {
        let start = Instant::now();
        loop {
            if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
                return Err("скасовано користувачем".into());
            }
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(format!("тайм-аут {} с — сервер не відповів", timeout.as_secs()));
            }
            match self.rx.recv_timeout(left.min(Duration::from_millis(200))) {
                // пропускаємо запити сервера до клієнта і чужі відповіді
                Ok(Some(v)) if v.get("id").and_then(|i| i.as_i64()) == Some(id) => return Ok(v),
                Ok(Some(_)) => {}
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err("MCP-сервер завершився".into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with(INIT_TIMEOUT, None, method, params)
    }

    fn request_with(&mut self, timeout: Duration, cancel: Option<&AtomicBool>, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.stdin
            .write_all(encode(&msg).as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("запис у stdin сервера: {e}"))?;
        let resp = self.read_message(id, timeout, cancel)?;
        if let Some(err) = resp.get("error") {
            return Err(format!("MCP-помилка: {err}"));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        self.stdin
            .write_all(encode(&msg).as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("запис у stdin сервера: {e}"))
    }

    pub fn list_tools(&mut self) -> Result<Vec<McpToolInfo>, String> {
        let result = self.request("tools/list", json!({}))?;
        Ok(result
            .get("tools")
            .and_then(|t| t.as_array())
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|t| {
                        let name = t["name"].as_str().filter(|n| !n.is_empty())?.to_string();
                        Some(McpToolInfo {
                            name,
                            description: t["description"].as_str().unwrap_or("").chars().take(200).collect(),
                            schema: t.get("inputSchema").cloned().unwrap_or(json!({"type":"object"})),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Викликати інструмент. Повертає текст (content[] → concat).
    pub fn call_tool(&mut self, name: &str, args: Value) -> Result<String, String> {
        self.call_tool_with(name, args, None)
    }

    /// Виклик тула з тайм-аутом і можливістю скасування.
    pub fn call_tool_with(&mut self, name: &str, args: Value, cancel: Option<&AtomicBool>) -> Result<String, String> {
        let result = self.request_with(CALL_TIMEOUT, cancel, "tools/call", json!({"name": name, "arguments": args}))?;
        let text = text_of(&result);
        if result.get("isError").and_then(|e| e.as_bool()) == Some(true) {
            return Ok(format!("ERROR: {text}"));
        }
        Ok(text)
    }
}

impl Drop for McpConnection {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            // через cmd /c сервер — онук, тож вбиваємо все дерево
            crate::tools::kill_tree(c.id());
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn text_of(result: &Value) -> String {
    let mut out = String::new();
    if let Some(items) = result.get("content").and_then(|c| c.as_array()) {
        for item in items {
            if let Some(t) = item["text"].as_str() {
                out.push_str(t);
                out.push('\n');
            }
        }
    }
    let s = if out.trim().is_empty() { serde_json::to_string(result).unwrap_or_default() } else { out };
    crate::tools::cap_head_tail(s)
}

/// Ім'я тула для API: лише [A-Za-z0-9_-], ≤64.
fn api_name(server: &str, tool: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>();
    let mut n = format!("{}__{}", clean(server), clean(tool));
    n.truncate(64);
    n
}

struct Entry {
    cfg: McpServer,
    conn: Option<McpConnection>,
    tools: Vec<McpToolInfo>,
    error: Option<String>,
    failed_at: Option<Instant>,
}

/// Стан сервера для GUI.
#[derive(Clone, Debug)]
pub struct McpStatus {
    pub name: String,
    pub enabled: bool,
    pub tools: usize,
    pub error: Option<String>,
}

/// Пул постійних MCP-з'єднань.
#[derive(Default)]
pub struct McpPool {
    entries: Vec<Entry>,
}

impl McpPool {
    /// Привести пул у відповідність до конфігу: запустити нові/увімкнені, зупинити вимкнені.
    pub fn sync(&mut self, servers: &[McpServer]) {
        self.entries.retain(|e| servers.iter().any(|s| s.enabled && *s == e.cfg));
        for s in servers.iter().filter(|s| s.enabled) {
            let idx = match self.entries.iter().position(|e| e.cfg == *s) {
                Some(i) => i,
                None => {
                    self.entries.push(Entry { cfg: s.clone(), conn: None, tools: vec![], error: None, failed_at: None });
                    self.entries.len() - 1
                }
            };
            let e = &mut self.entries[idx];
            let retry = e.failed_at.map(|t| t.elapsed() > Duration::from_secs(30)).unwrap_or(true);
            if e.conn.is_none() && retry {
                match McpConnection::spawn(s).and_then(|mut c| c.list_tools().map(|t| (c, t))) {
                    Ok((c, tools)) => {
                        e.conn = Some(c);
                        e.tools = tools;
                        e.error = None;
                        e.failed_at = None;
                    }
                    Err(err) => {
                        e.error = Some(err);
                        e.failed_at = Some(Instant::now());
                    }
                }
            }
        }
    }

    pub fn defs(&self) -> Vec<ToolDef> {
        self.entries
            .iter()
            .filter(|e| e.conn.is_some())
            .flat_map(|e| {
                e.tools.iter().map(move |t| {
                    let desc = if t.description.is_empty() { format!("MCP tool of {}", e.cfg.name) } else { t.description.clone() };
                    ToolDef::new(&api_name(&e.cfg.name, &t.name), &desc, t.schema.clone())
                })
            })
            .collect()
    }

    /// Викликати MCP-тул за API-іменем. None — такого тула немає.
    pub fn call(&mut self, api: &str, args: Value) -> Option<String> {
        self.call_with(api, args, None)
    }

    /// Виклик за API-іменем з можливістю скасування («Стоп» не чекає тайм-ауту).
    pub fn call_with(&mut self, api: &str, args: Value, cancel: Option<&AtomicBool>) -> Option<String> {
        for e in &mut self.entries {
            let Some(t) = e.tools.iter().find(|t| api_name(&e.cfg.name, &t.name) == api) else { continue };
            let tool = t.name.clone();
            let Some(conn) = e.conn.as_mut() else {
                return Some(format!("ERROR: MCP server '{}' is down", e.cfg.name));
            };
            return Some(match conn.call_tool_with(&tool, args, cancel) {
                Ok(t) => t,
                Err(err) => {
                    e.conn = None;
                    e.error = Some(err.clone());
                    e.failed_at = Some(Instant::now());
                    format!("ERROR: {err}")
                }
            });
        }
        None
    }

    pub fn status(&self, servers: &[McpServer]) -> Vec<McpStatus> {
        servers
            .iter()
            .map(|s| {
                let e = self.entries.iter().find(|e| e.cfg == *s);
                McpStatus {
                    name: s.name.clone(),
                    enabled: s.enabled,
                    tools: e.filter(|e| e.conn.is_some()).map(|e| e.tools.len()).unwrap_or(0),
                    error: e.and_then(|e| e.error.clone()),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_decode_roundtrip() {
        let msg = json!({"jsonrpc":"2.0","id":1,"result":{"ok":true}});
        let line = encode(&msg);
        assert!(line.ends_with('\n'));
        assert_eq!(decode(&line).unwrap().0, msg);
    }

    #[test]
    fn notifications_are_ignored() {
        assert!(decode(r#"{"jsonrpc":"2.0","method":"notes/progress"}"#).is_none());
        assert!(decode("").is_none());
        assert!(decode("не json").is_none());
        assert!(decode(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#).is_some());
    }

    #[test]
    fn api_names_are_sanitized() {
        assert_eq!(api_name("my fs", "read.file"), "my_fs__read_file");
        assert!(api_name(&"x".repeat(50), &"y".repeat(50)).len() <= 64);
    }
}
