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
/// Помилка скасування («Стоп»); йде моделі, тому англійською.
const CANCELLED: &str = "cancelled by user";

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

/// Знайти команду в PATH з розширеннями PATHEXT (як cmd.exe, але без поточної теки).
#[cfg_attr(not(windows), allow(dead_code))]
fn find_on_path(cmd: &str, path: &std::ffi::OsStr, pathext: &str) -> Option<std::path::PathBuf> {
    let has_ext = std::path::Path::new(cmd).extension().is_some();
    for dir in std::env::split_paths(path).filter(|d| !d.as_os_str().is_empty()) {
        if has_ext && dir.join(cmd).is_file() {
            return Some(dir.join(cmd));
        }
        for ext in pathext.split(';').map(str::trim).filter(|e| !e.is_empty()) {
            let p = dir.join(format!("{cmd}{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Команда запуску: на Windows npx/uvx/… — це .cmd. Знайдений у PATH .exe/.cmd/.bat запускаємо напряму:
/// для .cmd/.bat std сам безпечно екранує аргументи (`&`, `|`, `%VAR%` у args не інтерпретуються cmd).
/// Інакше (не знайдено, .js/.vbs…) — як раніше через cmd /c.
fn server_command(server: &McpServer) -> Command {
    #[cfg(windows)]
    {
        let c = server.command.to_ascii_lowercase();
        if !c.ends_with(".exe") && !c.contains('\\') && !c.contains('/') && c != "cmd" {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            if let Some(p) = find_on_path(&server.command, &path, &pathext) {
                let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if ["exe", "com", "bat", "cmd"].contains(&ext.as_str()) {
                    let mut cmd = Command::new(p);
                    cmd.args(&server.args);
                    return cmd;
                }
            }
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
                // з'єднання лишається робочим: сервер дізнається про скасування, а його пізню відповідь пропустимо за id
                let _ = self.notify("notifications/cancelled", json!({"requestId": id, "reason": "cancelled by user"}));
                return Err(CANCELLED.into());
            }
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(format!("тайм-аут {} с — сервер не відповів", timeout.as_secs()));
            }
            match self.rx.recv_timeout(left.min(Duration::from_millis(200))) {
                // запит сервера до клієнта (має `method`) — не відповідь, навіть якщо id збігся
                Ok(Some(v)) if v.get("method").is_some() => self.answer_server_request(&v),
                Ok(Some(v)) if v.get("id").and_then(|i| i.as_i64()) == Some(id) => return Ok(v),
                // чужі (запізнілі) відповіді пропускаємо
                Ok(Some(_)) => {}
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err("MCP-сервер завершився".into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Відповісти на запит сервера: `ping` → `{}`, решта (sampling, roots…) не підтримується.
    fn answer_server_request(&mut self, req: &Value) {
        let Some(id) = req.get("id").cloned() else { return };
        let msg = if req["method"] == "ping" {
            json!({"jsonrpc":"2.0","id":id,"result":{}})
        } else {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
        };
        let _ = self.stdin.write_all(encode(&msg).as_bytes()).and_then(|_| self.stdin.flush());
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

/// FNV-1a: стабільний між запусками хеш для суфікса імені.
fn fnv1a(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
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

    /// Унікальні API-імена всіх тулів: (індекс сервера, індекс тула, ім'я).
    /// `api_name` втрачає не-ASCII і обрізає до 64, тож різні тули можуть злитися — при збігу додаємо хеш-суфікс.
    fn api_names(&self) -> Vec<(usize, usize, String)> {
        let mut used = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (ei, e) in self.entries.iter().enumerate() {
            for (ti, t) in e.tools.iter().enumerate() {
                let base = api_name(&e.cfg.name, &t.name);
                let mut n = base.clone();
                let mut k = 0u32;
                while !used.insert(n.clone()) {
                    k += 1;
                    let tag = format!("_{:08x}", fnv1a(&format!("{}\0{}\0{k}", e.cfg.name, t.name)));
                    n = format!("{}{tag}", &base[..base.len().min(64 - tag.len())]);
                }
                out.push((ei, ti, n));
            }
        }
        out
    }

    pub fn defs(&self) -> Vec<ToolDef> {
        self.api_names()
            .into_iter()
            .filter(|(ei, _, _)| self.entries[*ei].conn.is_some())
            .map(|(ei, ti, api)| {
                let (e, t) = (&self.entries[ei], &self.entries[ei].tools[ti]);
                let desc = if t.description.is_empty() { format!("MCP tool of {}", e.cfg.name) } else { t.description.clone() };
                ToolDef::new(&api, &desc, t.schema.clone())
            })
            .collect()
    }

    /// Викликати MCP-тул за API-іменем. None — такого тула немає.
    pub fn call(&mut self, api: &str, args: Value) -> Option<String> {
        self.call_with(api, args, None)
    }

    /// Виклик за API-іменем з можливістю скасування («Стоп» не чекає тайм-ауту).
    pub fn call_with(&mut self, api: &str, args: Value, cancel: Option<&AtomicBool>) -> Option<String> {
        let (ei, ti, _) = self.api_names().into_iter().find(|(_, _, n)| n == api)?;
        let e = &mut self.entries[ei];
        let tool = e.tools[ti].name.clone();
        let Some(conn) = e.conn.as_mut() else {
            return Some(format!("ERROR: MCP server '{}' is down", e.cfg.name));
        };
        Some(match conn.call_tool_with(&tool, args, cancel) {
            Ok(t) => t,
            // «Стоп» — не збій сервера: з'єднання лишаємо
            Err(err) if err == CANCELLED => format!("ERROR: {err}"),
            Err(err) => {
                e.conn = None;
                e.error = Some(err.clone());
                e.failed_at = Some(Instant::now());
                format!("ERROR: {err}")
            }
        })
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

    fn entry(server: &str, tools: &[&str]) -> Entry {
        let info = |n: &&str| McpToolInfo { name: n.to_string(), description: String::new(), schema: json!({"type":"object"}) };
        Entry { cfg: McpServer { name: server.into(), command: "x".into(), args: vec![], enabled: true }, conn: None, tools: tools.iter().map(info).collect(), error: None, failed_at: None }
    }

    #[test]
    fn colliding_api_names_get_unique_suffixes() {
        // кирилиця → '_' : «файли» і «диски» дають однакове «_____»; «my fs» і «my_fs» теж збігаються
        let pool = McpPool { entries: vec![entry("файли", &["read", "read"]), entry("диски", &["read"]), entry("my fs", &["x"]), entry("my_fs", &["x"])] };
        let names: Vec<String> = pool.api_names().into_iter().map(|(_, _, n)| n).collect();
        assert_eq!(names[0], "_______read");
        let set: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(set.len(), names.len(), "{names:?}");
        assert!(names.iter().all(|n| n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')));
        // довгі імена: суфікс уміщається в 64
        let long = McpPool { entries: vec![entry(&"s".repeat(70), &["a"]), entry(&"s".repeat(71), &["a"])] };
        let n = long.api_names();
        assert_ne!(n[0].2, n[1].2);
        assert!(n[1].2.len() <= 64);
        // імена стабільні між викликами (defs і call_with мають збігатися)
        assert_eq!(pool.api_names(), pool.api_names());
    }

    #[test]
    fn finds_commands_on_path_with_pathext() {
        let dir = std::env::temp_dir().join(format!("damask_findpath_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tool1.CMD"), "").unwrap();
        let path = std::env::join_paths([std::path::PathBuf::from(""), dir.join("nope"), dir.clone()]).unwrap();
        let found = find_on_path("tool1", &path, ".COM;.EXE;.BAT;.CMD").unwrap();
        assert_eq!(found.file_name().unwrap().to_string_lossy().to_ascii_lowercase(), "tool1.cmd");
        assert!(find_on_path("tool2", &path, ".EXE;.CMD").is_none());
        assert!(find_on_path("tool1.CMD", &path, ".EXE").is_some());
        std::fs::remove_dir_all(&dir).ok();
    }
}
