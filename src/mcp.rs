//! MCP-клієнт (stdio + Streamable HTTP) та пул постійних з'єднань (сервери живуть між ходами
//! і вбиваються при закритті/вимкненні — без витоку процесів).
use crate::config::{parse_cli_args, strip_bom, McpServer};
use crate::openai::ToolDef;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Тайм-аут handshake і tools/list.
const INIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Тайм-аут одного виклику тула.
const CALL_TIMEOUT: Duration = Duration::from_secs(180);
/// Помилка скасування («Стоп»); йде моделі, тому англійською.
const CANCELLED: &str = "cancelled by user";
/// Префікс JSON-RPC-помилки у відповіді: сервер живий і відповів, з'єднання не рвемо.
const RPC_ERROR: &str = "MCP-помилка: ";
/// Максимум рядків stderr/HTTP-логів на один сервер.
const MAX_LOG_LINES: usize = 50;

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

enum Transport {
    Stdio {
        child: Option<Child>,
        stdin: Box<dyn Write + Send>,
        /// Повідомлення від окремого потоку-читача (None — сервер закрив stdout).
        rx: mpsc::Receiver<Option<Value>>,
        next_id: i64,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
        session_id: Option<String>,
        next_id: i64,
    },
}

pub struct McpConnection {
    transport: Transport,
    logs: Arc<Mutex<VecDeque<String>>>,
    tools_changed: Arc<AtomicBool>,
}

fn push_log(logs: &Arc<Mutex<VecDeque<String>>>, line: String) {
    if let Ok(mut q) = logs.lock() {
        if q.len() >= MAX_LOG_LINES {
            q.pop_front();
        }
        q.push_back(line);
    }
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
    let mut cmd = {
        #[cfg(windows)]
        {
            let c = server.command.to_ascii_lowercase();
            if !c.ends_with(".exe") && !c.contains('\\') && !c.contains('/') && c != "cmd" {
                let path = std::env::var_os("PATH").unwrap_or_default();
                let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
                if let Some(p) = find_on_path(&server.command, &path, &pathext) {
                    let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                    if ["exe", "com", "bat", "cmd"].contains(&ext.as_str()) {
                        let mut c2 = Command::new(p);
                        c2.args(&server.args);
                        c2
                    } else {
                        let mut c2 = Command::new("cmd.exe");
                        c2.arg("/D").arg("/C").arg(&server.command).args(&server.args);
                        c2
                    }
                } else {
                    let mut c2 = Command::new("cmd.exe");
                    c2.arg("/D").arg("/C").arg(&server.command).args(&server.args);
                    c2
                }
            } else {
                let mut c2 = Command::new(&server.command);
                c2.args(&server.args);
                c2
            }
        }
        #[cfg(not(windows))]
        {
            let mut c2 = Command::new(&server.command);
            c2.args(&server.args);
            c2
        }
    };
    if !server.env.is_empty() {
        cmd.envs(&server.env);
    }
    if let Some(cwd) = server.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        cmd.current_dir(cwd);
    }
    cmd
}

impl McpConnection {
    /// Запустити сервер (stdio без вікна консолі або HTTP) і зробити handshake `initialize`.
    pub fn spawn(server: &McpServer) -> Result<McpConnection, String> {
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES)));
        Self::spawn_with_logs(server, logs)
    }

    fn spawn_with_logs(server: &McpServer, logs: Arc<Mutex<VecDeque<String>>>) -> Result<McpConnection, String> {
        let tools_changed = Arc::new(AtomicBool::new(false));
        let transport = if !server.url.trim().is_empty() {
            Transport::Http {
                url: server.url.trim().to_string(),
                headers: server.headers.clone(),
                session_id: None,
                next_id: 1,
            }
        } else {
            if server.command.trim().is_empty() {
                return Err(l!("MCP server has neither command nor url", "MCP-сервер не має ні команди, ні URL").into());
            }
            let mut cmd = server_command(server);
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(crate::tools::CREATE_NO_WINDOW);
            }
            let mut child = cmd.spawn().map_err(|e| lf!("failed to start '{}': {e}", "не вдалося запустити '{}': {e}", server.command))?;
            let stdin = child.stdin.take().ok_or(l!("no stdin", "немає stdin"))?;
            let stdout = child.stdout.take().ok_or(l!("no stdout", "немає stdout"))?;
            if let Some(stderr) = child.stderr.take() {
                let err_logs = Arc::clone(&logs);
                let _ = std::thread::Builder::new().name("mcp-stderr".into()).spawn(move || {
                    let mut r = BufReader::new(stderr);
                    let mut buf = Vec::new();
                    loop {
                        buf.clear();
                        match r.read_until(b'\n', &mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let line = String::from_utf8_lossy(&buf).trim_end_matches(&['\r', '\n'][..]).to_string();
                                push_log(&err_logs, line);
                            }
                        }
                    }
                });
            }
            let (tx, rx) = mpsc::channel();
            let tc_flag = Arc::clone(&tools_changed);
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
                                let trimmed = line.trim();
                                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                                    if v.get("method").and_then(|m| m.as_str()) == Some("notifications/tools/list_changed") && v.get("id").is_none() {
                                        tc_flag.store(true, Ordering::Relaxed);
                                        continue;
                                    }
                                }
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
            Transport::Stdio { child: Some(child), stdin: Box::new(stdin), rx, next_id: 1 }
        };
        let mut conn = McpConnection { transport, logs, tools_changed };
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

    pub fn logs(&self) -> Vec<String> {
        self.logs.lock().map(|q| q.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn take_tools_changed(&self) -> bool {
        self.tools_changed.swap(false, Ordering::Relaxed)
    }

    /// Чекати відповідь з потрібним id (stdio): з тайм-аутом і перевіркою «Стоп».
    fn read_stdio_message(
        stdin: &mut Box<dyn Write + Send>,
        rx: &mpsc::Receiver<Option<Value>>,
        id: i64,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value, String> {
        let start = Instant::now();
        loop {
            if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
                // з'єднання лишається робочим: сервер дізнається про скасування, а його пізню відповідь пропустимо за id
                let msg = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId": id, "reason": "cancelled by user"}});
                let _ = stdin.write_all(encode(&msg).as_bytes()).and_then(|_| stdin.flush());
                return Err(CANCELLED.into());
            }
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(format!("тайм-аут {} с — сервер не відповів", timeout.as_secs()));
            }
            match rx.recv_timeout(left.min(Duration::from_millis(200))) {
                // запит сервера до клієнта (має `method`) — не відповідь, навіть якщо id збігся
                Ok(Some(v)) if v.get("method").is_some() => Self::answer_stdio_request(stdin, &v),
                Ok(Some(v)) if v.get("id").and_then(|i| i.as_i64()) == Some(id) => return Ok(v),
                // чужі (запізнілі) відповіді пропускаємо
                Ok(Some(_)) => {}
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err("MCP-сервер завершився".into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Відповісти на запит сервера: `ping` → `{}`, решта (sampling, roots…) не підтримується.
    fn answer_stdio_request(stdin: &mut Box<dyn Write + Send>, req: &Value) {
        let Some(id) = req.get("id").cloned() else { return };
        let msg = if req["method"] == "ping" {
            json!({"jsonrpc":"2.0","id":id,"result":{}})
        } else {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
        };
        let _ = stdin.write_all(encode(&msg).as_bytes()).and_then(|_| stdin.flush());
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with(INIT_TIMEOUT, None, method, params)
    }

    fn request_with(&mut self, timeout: Duration, cancel: Option<&AtomicBool>, method: &str, params: Value) -> Result<Value, String> {
        let resp = match &mut self.transport {
            Transport::Stdio { stdin, rx, next_id, .. } => {
                let id = *next_id;
                *next_id += 1;
                let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
                stdin
                    .write_all(encode(&msg).as_bytes())
                    .and_then(|_| stdin.flush())
                    .map_err(|e| format!("запис у stdin сервера: {e}"))?;
                Self::read_stdio_message(stdin, rx, id, timeout, cancel)?
            }
            Transport::Http { url, headers, session_id, next_id } => {
                let id = *next_id;
                *next_id += 1;
                let body = serde_json::to_string(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).map_err(|e| e.to_string())?;
                match http_post(url, headers, session_id, body, Some(id), timeout, cancel, &self.logs, &self.tools_changed) {
                    Ok(v) => v.unwrap_or(Value::Null),
                    Err(e) if e == CANCELLED => {
                        // як і для stdio: сервер має дізнатися про скасування; у фоні, щоб «Стоп» не чекав мережу
                        let msg = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId": id, "reason": CANCELLED}}).to_string();
                        let (url, headers, sid, logs) = (url.clone(), headers.clone(), session_id.clone(), Arc::clone(&self.logs));
                        let _ = std::thread::Builder::new().name("mcp-cancel".into()).spawn(move || {
                            let _ = http_post_sync(&url, &headers, sid.as_deref(), &msg, Duration::from_secs(5), &logs);
                        });
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        if let Some(err) = resp.get("error") {
            return Err(format!("{RPC_ERROR}{err}"));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        match &mut self.transport {
            Transport::Stdio { stdin, .. } => stdin
                .write_all(encode(&msg).as_bytes())
                .and_then(|_| stdin.flush())
                .map_err(|e| format!("запис у stdin сервера: {e}")),
            Transport::Http { url, headers, session_id, .. } => {
                let body = serde_json::to_string(&msg).map_err(|e| e.to_string())?;
                http_post(url, headers, session_id, body, None, INIT_TIMEOUT, None, &self.logs, &self.tools_changed)?;
                Ok(())
            }
        }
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
        if let Transport::Stdio { child, .. } = &mut self.transport {
            if let Some(mut c) = child.take() {
                // через cmd /c сервер — онук, тож вбиваємо все дерево
                crate::tools::kill_tree(c.id());
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

fn http_post(
    url: &str,
    headers: &BTreeMap<String, String>,
    session_id: &mut Option<String>,
    body: String,
    expected_id: Option<i64>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    logs: &Arc<Mutex<VecDeque<String>>>,
    tools_changed: &AtomicBool,
) -> Result<Option<Value>, String> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(CANCELLED.into());
    }
    let (res_body, content_type, new_sid) = if let Some(cancel_flag) = cancel {
        let url_s = url.to_string();
        let hdrs = headers.clone();
        let sid_s = session_id.clone();
        let logs_c = Arc::clone(logs);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("mcp-http".into())
            .spawn(move || {
                let r = http_post_sync(&url_s, &hdrs, sid_s.as_deref(), &body, timeout, &logs_c);
                let _ = tx.send(r);
            })
            .map_err(|e| e.to_string())?;
        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => break r?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("MCP HTTP thread terminated".into()),
            }
        }
    } else {
        http_post_sync(url, headers, session_id.as_deref(), &body, timeout, logs)?
    };
    if let Some(sid) = new_sid {
        *session_id = Some(sid);
    }
    match expected_id {
        None => Ok(None),
        Some(id) => parse_http_rpc_body(&res_body, &content_type, id, tools_changed).map(Some),
    }
}

fn http_post_sync(
    url: &str,
    headers: &BTreeMap<String, String>,
    session_id: Option<&str>,
    body: &str,
    timeout: Duration,
    logs: &Arc<Mutex<VecDeque<String>>>,
) -> Result<(String, String, Option<String>), String> {
    let agent = ureq::AgentBuilder::new().timeout(timeout).build();
    let mut req = agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream");
    if let Some(sid) = session_id {
        req = req.set("Mcp-Session-Id", sid);
    }
    for (k, v) in headers {
        if !k.trim().is_empty() {
            req = req.set(k.trim(), v);
        }
    }
    match req.send_string(body) {
        Ok(resp) => {
            let new_sid = resp.header("Mcp-Session-Id").map(str::trim).filter(|s| !s.is_empty()).map(String::from);
            let ct = resp.content_type().to_ascii_lowercase();
            let mut text = String::new();
            resp.into_reader()
                .take(16 << 20)
                .read_to_string(&mut text)
                .map_err(|e| format!("MCP HTTP read error: {e}"))?;
            Ok((text, ct, new_sid))
        }
        Err(ureq::Error::Status(code, r)) => {
            let mut text = String::new();
            let _ = r.into_reader().take(2000).read_to_string(&mut text);
            let msg = redact_headers(&format!("MCP HTTP {code}: {}", text.trim()), headers);
            push_log(logs, msg.clone());
            Err(msg)
        }
        Err(e) => {
            // ureq на некоректний заголовок пише «invalid header 'Authorization: Bearer <токен>'»
            let msg = redact_headers(&format!("MCP HTTP error: {e}"), headers);
            push_log(logs, msg.clone());
            Err(msg)
        }
    }
}

/// Прибрати значення заголовків (токени) з тексту помилки — він іде в логи GUI і моделі.
fn redact_headers(msg: &str, headers: &BTreeMap<String, String>) -> String {
    headers.values().fold(msg.to_string(), |m, v| {
        // «Bearer <токен>»: ховаємо і цілий рядок, і сам токен (сервер міг віддзеркалити лише його)
        let m = crate::openai::redact(&m, v);
        v.split_whitespace().filter(|p| p.len() >= 8).fold(m, |m, part| crate::openai::redact(&m, part))
    })
}

fn handle_rpc_value(v: Value, expected_id: i64, tools_changed: &AtomicBool) -> Option<Value> {
    if v.get("method").and_then(|m| m.as_str()) == Some("notifications/tools/list_changed") && v.get("id").is_none() {
        tools_changed.store(true, Ordering::Relaxed);
        return None;
    }
    // нотифікації й запити сервера до клієнта (мають `method`) — не відповідь, навіть якщо id збігся
    if v.get("method").is_some() {
        return None;
    }
    let id_ok = v.get("id").and_then(|i| i.as_i64()) == Some(expected_id)
        || v.get("id").and_then(|i| i.as_str()).and_then(|s| s.parse::<i64>().ok()) == Some(expected_id);
    if id_ok {
        Some(v)
    } else {
        None
    }
}

fn parse_http_rpc_body(body: &str, content_type: &str, expected_id: i64, tools_changed: &AtomicBool) -> Result<Value, String> {
    let trimmed = body.trim();
    if !content_type.contains("text/event-stream") {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(arr) = v.as_array() {
                for item in arr {
                    if let Some(hit) = handle_rpc_value(item.clone(), expected_id, tools_changed) {
                        return Ok(hit);
                    }
                }
                return Err(format!("MCP HTTP batch response had no result for id {expected_id}"));
            }
            if let Some(hit) = handle_rpc_value(v.clone(), expected_id, tools_changed) {
                return Ok(hit);
            }
            if v.get("result").is_some() || v.get("error").is_some() {
                return Ok(v);
            }
        }
    }
    // SSE fallback or explicit text/event-stream
    let mut data_buf = String::new();
    let flush_event = |buf: &mut String| -> Option<Value> {
        if buf.is_empty() {
            return None;
        }
        let chunk = std::mem::take(buf);
        let Ok(v) = serde_json::from_str::<Value>(chunk.trim()) else {
            return None;
        };
        handle_rpc_value(v, expected_id, tools_changed)
    };
    for raw_line in body.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(hit) = flush_event(&mut data_buf) {
                return Ok(hit);
            }
            continue;
        }
        if let Some(d) = line.strip_prefix("data:") {
            let d = d.trim_start();
            if d == "[DONE]" {
                continue;
            }
            if !data_buf.is_empty() {
                data_buf.push('\n');
            }
            data_buf.push_str(d);
        }
    }
    if let Some(hit) = flush_event(&mut data_buf) {
        return Ok(hit);
    }
    Err(format!("MCP HTTP response had no JSON-RPC result for id {expected_id}"))
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err(format!("invalid base64 byte: 0x{b:02x}")),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn save_mcp_image(data: &str, mime: Option<&str>, idx: usize) -> Option<String> {
    let bytes = decode_base64(data).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let dir = std::env::temp_dir().join("damask-screenshots");
    std::fs::create_dir_all(&dir).ok()?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let ext = match mime {
        Some(m) if m.eq_ignore_ascii_case("image/jpeg") || m.eq_ignore_ascii_case("image/jpg") => "jpg",
        _ => "png",
    };
    let name = if idx == 0 {
        format!("mcp_{ms}.{ext}")
    } else {
        format!("mcp_{ms}_{idx}.{ext}")
    };
    let path = dir.join(name);
    std::fs::write(&path, &bytes).ok()?;
    Some(path.display().to_string())
}

fn text_of(result: &Value) -> String {
    let mut out = String::new();
    let mut media_lines = Vec::new();
    if let Some(items) = result.get("content").and_then(|c| c.as_array()) {
        for (idx, item) in items.iter().enumerate() {
            if item.get("type").and_then(|t| t.as_str()) == Some("image") {
                if let Some(data) = item.get("data").and_then(|d| d.as_str()) {
                    let mime = item.get("mimeType").and_then(|m| m.as_str());
                    if let Some(full_path) = save_mcp_image(data, mime, idx) {
                        media_lines.push(format!("[MEDIA:{full_path}]"));
                    }
                }
            } else if let Some(t) = item["text"].as_str() {
                out.push_str(t);
                out.push('\n');
            }
        }
    }
    let mut s = if out.trim().is_empty() {
        if media_lines.is_empty() {
            serde_json::to_string(result).unwrap_or_default()
        } else {
            String::new()
        }
    } else {
        crate::tools::cap_head_tail(out)
    };
    for ml in media_lines {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&ml);
    }
    s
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

fn tool_approx_tokens(name: &str, desc: &str, schema: &Value) -> u32 {
    ((name.len() + desc.len() + schema.to_string().len() + 20) / 3) as u32
}

fn same_connection_cfg(a: &McpServer, b: &McpServer) -> bool {
    a.name == b.name
        && a.command == b.command
        && a.args == b.args
        && a.url == b.url
        && a.env == b.env
        && a.cwd == b.cwd
        && a.headers == b.headers
}

struct Entry {
    cfg: McpServer,
    conn: Option<McpConnection>,
    tools: Vec<McpToolInfo>,
    error: Option<String>,
    failed_at: Option<Instant>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

impl Entry {
    fn logs_snapshot(&self) -> Vec<String> {
        self.logs.lock().map(|q| q.iter().cloned().collect()).unwrap_or_default()
    }
}

/// Стан сервера для GUI.
#[derive(Clone, Debug)]
pub struct McpStatus {
    pub name: String,
    pub enabled: bool,
    pub tools: usize,
    pub enabled_tools: usize,
    pub approx_tokens: u32,
    pub tool_names: Vec<(String, String, u32)>,
    pub logs: Vec<String>,
    pub error: Option<String>,
}

/// Пул постійних MCP-з'єднань.
#[derive(Default)]
pub struct McpPool {
    entries: Vec<Entry>,
}

impl McpPool {
    /// Привести пул у відповідність до конфігу: запустити нові/увімкнені паралельно, зупинити вимкнені, зберегти порядок.
    pub fn sync(&mut self, servers: &[McpServer]) {
        let mut old = std::mem::take(&mut self.entries);
        let mut next: Vec<Entry> = Vec::with_capacity(servers.len());
        for s in servers.iter().filter(|s| s.enabled) {
            if let Some(pos) = old.iter().position(|e| same_connection_cfg(&e.cfg, s)) {
                let mut e = old.remove(pos);
                e.cfg = s.clone();
                next.push(e);
            } else {
                next.push(Entry {
                    cfg: s.clone(),
                    conn: None,
                    tools: vec![],
                    error: None,
                    failed_at: None,
                    logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES))),
                });
            }
        }
        drop(old);

        // Оновити список тулів, якщо сервер надіслав notifications/tools/list_changed
        for e in &mut next {
            if e.conn.as_ref().is_some_and(|c| c.take_tools_changed()) {
                if let Some(conn) = e.conn.as_mut() {
                    match conn.list_tools() {
                        Ok(tools) => {
                            e.tools = tools;
                            e.error = None;
                        }
                        Err(err) => {
                            e.conn = None;
                            e.error = Some(err);
                            e.failed_at = Some(Instant::now());
                        }
                    }
                }
            }
        }

        // Паралельно запустити непідключені увімкнені сервери (окрім тих, що на 30с паузі після збою)
        let to_start: Vec<(usize, McpServer, Arc<Mutex<VecDeque<String>>>)> = next
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let retry = e.failed_at.map(|t| t.elapsed() > Duration::from_secs(30)).unwrap_or(true);
                e.conn.is_none() && retry
            })
            .map(|(idx, e)| (idx, e.cfg.clone(), Arc::clone(&e.logs)))
            .collect();

        if !to_start.is_empty() {
            let results: Vec<(usize, Result<(McpConnection, Vec<McpToolInfo>), String>)> = std::thread::scope(|scope| {
                let handles: Vec<_> = to_start
                    .into_iter()
                    .map(|(idx, cfg, logs)| {
                        let h = scope.spawn(move || McpConnection::spawn_with_logs(&cfg, logs).and_then(|mut c| c.list_tools().map(|t| (c, t))));
                        (idx, h)
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|(idx, h)| {
                        let res = h.join().unwrap_or_else(|_| Err("MCP spawn thread panicked".into()));
                        (idx, res)
                    })
                    .collect()
            });
            for (idx, res) in results {
                let e = &mut next[idx];
                match res {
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
        self.entries = next;
    }

    /// Скинути з'єднання і помилку/таймер сервера, щоб наступний `sync()` перепідключив його одразу.
    pub fn restart(&mut self, name: &str) {
        for e in &mut self.entries {
            if e.cfg.name == name {
                e.conn = None;
                e.tools.clear();
                e.error = None;
                e.failed_at = None;
                if let Ok(mut q) = e.logs.lock() {
                    q.clear();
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
            .filter(|(ei, ti, _)| {
                let e = &self.entries[*ei];
                e.conn.is_some() && !e.cfg.disabled_tools.iter().any(|d| d == &e.tools[*ti].name)
            })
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
        if e.cfg.disabled_tools.iter().any(|d| d == &tool) {
            return Some(format!("ERROR: MCP tool '{tool}' on server '{}' is disabled", e.cfg.name));
        }
        let Some(conn) = e.conn.as_mut() else {
            return Some(format!("ERROR: MCP server '{}' is down", e.cfg.name));
        };
        let out = match conn.call_tool_with(&tool, args, cancel) {
            Ok(t) => t,
            // «Стоп» і JSON-RPC-помилка (невідомий тул, погані аргументи) — не збій сервера: з'єднання лишаємо
            Err(err) if err == CANCELLED || err.starts_with(RPC_ERROR) => format!("ERROR: {err}"),
            Err(err) => {
                e.conn = None;
                e.error = Some(err.clone());
                e.failed_at = Some(Instant::now());
                return Some(format!("ERROR: {err}"));
            }
        };
        if let Some(conn) = e.conn.as_mut() {
            if conn.take_tools_changed() {
                if let Ok(tools) = conn.list_tools() {
                    e.tools = tools;
                }
            }
        }
        Some(out)
    }

    pub fn status(&self, servers: &[McpServer]) -> Vec<McpStatus> {
        servers
            .iter()
            .map(|s| {
                let e = self.entries.iter().find(|e| same_connection_cfg(&e.cfg, s));
                let connected = e.filter(|e| e.conn.is_some());
                let (tools, enabled_tools, approx_tokens, tool_names) = if let Some(entry) = connected {
                    let mut names = Vec::with_capacity(entry.tools.len());
                    let mut en_count = 0usize;
                    let mut en_tokens = 0u32;
                    for t in &entry.tools {
                        let tok = tool_approx_tokens(&t.name, &t.description, &t.schema);
                        if !s.disabled_tools.iter().any(|d| d == &t.name) {
                            en_count += 1;
                            en_tokens = en_tokens.saturating_add(tok);
                        }
                        names.push((t.name.clone(), t.description.clone(), tok));
                    }
                    (entry.tools.len(), en_count, en_tokens, names)
                } else {
                    (0, 0, 0, Vec::new())
                };
                McpStatus {
                    name: s.name.clone(),
                    enabled: s.enabled,
                    tools,
                    enabled_tools,
                    approx_tokens,
                    tool_names,
                    logs: e.map(|e| e.logs_snapshot()).unwrap_or_default(),
                    error: e.and_then(|e| e.error.clone()),
                }
            })
            .collect()
    }
}

fn parse_string_map(v: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(obj) = v.and_then(|x| x.as_object()) else {
        return map;
    };
    for (k, val) in obj {
        let s = match val {
            Value::String(s) => s.clone(),
            Value::Number(_) | Value::Bool(_) => val.to_string(),
            _ => continue,
        };
        map.insert(k.clone(), s);
    }
    map
}

fn parse_imported_server(fallback_name: Option<&str>, v: &Value) -> Result<McpServer, String> {
    let obj = v.as_object().ok_or_else(|| "MCP server entry must be a JSON object".to_string())?;
    let command = obj.get("command").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let explicit_name = obj.get("name").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let name = match (explicit_name, fallback_name.map(str::trim).filter(|s| !s.is_empty())) {
        (Some(n), _) | (None, Some(n)) => n.to_string(),
        (None, None) => {
            if !command.is_empty() {
                std::path::Path::new(&command)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "mcp-server".into())
            } else if !url.is_empty() {
                "mcp-http".into()
            } else {
                return Err("MCP server entry is missing 'name'".into());
            }
        }
    };
    if command.is_empty() && url.is_empty() {
        return Err(format!("MCP server '{name}' needs 'command' or 'url'"));
    }
    let args = match obj.get("args") {
        Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Some(Value::String(s)) => parse_cli_args(s),
        _ => Vec::new(),
    };
    let env = parse_string_map(obj.get("env"));
    let cwd = obj.get("cwd").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let headers = parse_string_map(obj.get("headers"));
    let enabled = if obj.get("disabled").and_then(|x| x.as_bool()) == Some(true) {
        false
    } else if let Some(en) = obj.get("enabled").and_then(|x| x.as_bool()) {
        en
    } else {
        true
    };
    let disabled_tools = obj
        .get("disabled_tools")
        .or_else(|| obj.get("disabledTools"))
        .and_then(|x| x.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Ok(McpServer { name, command, args, enabled, url, env, cwd, headers, disabled_tools })
}

fn parse_server_collection(v: &Value) -> Result<Vec<McpServer>, String> {
    let mut out = Vec::new();
    match v {
        Value::Object(map) => {
            for (name, val) in map {
                out.push(parse_imported_server(Some(name), val)?);
            }
        }
        Value::Array(arr) => {
            for val in arr {
                out.push(parse_imported_server(None, val)?);
            }
        }
        _ => return Err("Expected an object map or array of MCP servers".into()),
    }
    Ok(out)
}

/// Імпортувати MCP-сервери з JSON (`{"mcpServers": {...}}`, `{"servers": ...}`, масив або один об'єкт).
pub fn import_mcp_json(raw: &str) -> Result<Vec<McpServer>, String> {
    let v: Value = serde_json::from_str(strip_bom(raw).trim()).map_err(|e| format!("Invalid JSON: {e}"))?;
    let list = match &v {
        Value::Array(_) => parse_server_collection(&v)?,
        Value::Object(obj) => {
            if let Some(m) = obj.get("mcpServers") {
                parse_server_collection(m)?
            } else if let Some(m) = obj.get("servers") {
                parse_server_collection(m)?
            } else if obj.contains_key("command") || obj.contains_key("url") || obj.contains_key("serverUrl") || obj.contains_key("name") {
                vec![parse_imported_server(None, &v)?]
            } else {
                parse_server_collection(&v)?
            }
        }
        _ => return Err("JSON root must be an object or array".into()),
    };
    if list.is_empty() {
        return Err("No MCP servers found in JSON".into());
    }
    Ok(list)
}

/// Готові пресети популярних MCP-серверів: (назва, опис, конфіг).
pub fn default_mcp_presets() -> Vec<(&'static str, &'static str, McpServer)> {
    vec![
        (
            "Playwright",
            "Browser automation & web testing (@playwright/mcp)",
            McpServer {
                name: "playwright".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@playwright/mcp@latest".into()],
                enabled: true,
                ..Default::default()
            },
        ),
        (
            "Context7",
            "Up-to-date library docs & code examples (@upstash/context7-mcp)",
            McpServer {
                name: "context7".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@upstash/context7-mcp@latest".into()],
                enabled: true,
                ..Default::default()
            },
        ),
        (
            "Filesystem",
            "Sandboxed file operations (@modelcontextprotocol/server-filesystem)",
            McpServer {
                name: "filesystem".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-filesystem".into(), ".".into()],
                enabled: true,
                ..Default::default()
            },
        ),
        (
            "GitHub",
            "GitHub repos, issues & PRs (@modelcontextprotocol/server-github)",
            McpServer {
                name: "github".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                enabled: true,
                env: [("GITHUB_PERSONAL_ACCESS_TOKEN".into(), String::new())].into_iter().collect(),
                ..Default::default()
            },
        ),
        (
            "SQLite",
            "Query & inspect SQLite databases (uvx mcp-server-sqlite)",
            McpServer {
                name: "sqlite".into(),
                command: "uvx".into(),
                args: vec!["mcp-server-sqlite".into(), "--db-path".into(), "data.db".into()],
                enabled: true,
                ..Default::default()
            },
        ),
        (
            "Fetch",
            "Fetch web pages as markdown (uvx mcp-server-fetch)",
            McpServer {
                name: "fetch".into(),
                command: "uvx".into(),
                args: vec!["mcp-server-fetch".into()],
                enabled: true,
                ..Default::default()
            },
        ),
    ]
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
        Entry {
            cfg: McpServer { name: server.into(), command: "x".into(), args: vec![], enabled: true, ..Default::default() },
            conn: None,
            tools: tools.iter().map(info).collect(),
            error: None,
            failed_at: None,
            logs: Arc::new(Mutex::new(VecDeque::new())),
        }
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

    #[test]
    fn import_mcp_json_supports_all_shapes() {
        let claude = r#"{
            "mcpServers": {
                "fs": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "."], "env": {"FOO": "bar"}, "cwd": "C:\\proj"},
                "remote": {"url": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer tok"}, "disabled": true}
            }
        }"#;
        let list = import_mcp_json(claude).unwrap();
        assert_eq!(list.len(), 2);
        let fs_s = list.iter().find(|s| s.name == "fs").unwrap();
        assert_eq!(fs_s.command, "npx");
        assert_eq!(fs_s.env.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(fs_s.cwd.as_deref(), Some("C:\\proj"));
        assert!(fs_s.enabled);
        let rem = list.iter().find(|s| s.name == "remote").unwrap();
        assert_eq!(rem.url, "https://mcp.example.com/mcp");
        assert_eq!(rem.headers.get("Authorization").map(String::as_str), Some("Bearer tok"));
        assert!(!rem.enabled);

        let vscode = r#"{"servers": {"c7": {"command": "npx", "args": "-y @upstash/context7-mcp"}}}"#;
        let vlist = import_mcp_json(vscode).unwrap();
        assert_eq!(vlist[0].name, "c7");
        assert_eq!(vlist[0].args, vec!["-y", "@upstash/context7-mcp"]);

        let single = r#"{"name": "one", "url": "http://127.0.0.1:9000/mcp", "enabled": false}"#;
        let slist = import_mcp_json(single).unwrap();
        assert_eq!(slist.len(), 1);
        assert!(!slist[0].enabled);

        let arr = r#"[{"name": "a", "command": "uvx", "args": ["mcp-server-fetch"]}]"#;
        assert_eq!(import_mcp_json(arr).unwrap()[0].name, "a");
    }

    #[test]
    fn disabled_tools_are_filtered_and_rejected() {
        let mut e = entry("srv", &["keep", "drop"]);
        e.cfg.disabled_tools = vec!["drop".into()];
        // Fake an active-like check via Transport::Http so defs() and call_with() test filtering without spawning
        e.conn = Some(McpConnection {
            transport: Transport::Http { url: "http://127.0.0.1:1".into(), headers: BTreeMap::new(), session_id: None, next_id: 1 },
            logs: Arc::clone(&e.logs),
            tools_changed: Arc::new(AtomicBool::new(false)),
        });
        let cfg = e.cfg.clone();
        let mut pool = McpPool { entries: vec![e] };
        let defs = pool.defs();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].function.name, "srv__keep");
        let st = pool.status(&[cfg]);
        assert_eq!(st[0].tools, 2);
        assert_eq!(st[0].enabled_tools, 1);
        assert_eq!(st[0].tool_names.len(), 2);
        assert!(st[0].approx_tokens > 0);
        let err = pool.call_with("srv__drop", json!({}), None).unwrap();
        assert!(err.starts_with("ERROR:") && err.contains("disabled"), "{err}");
    }

    #[test]
    fn restart_clears_connection_error_and_cooldown() {
        let mut e = entry("srv", &["t"]);
        e.error = Some("boom".into());
        e.failed_at = Some(Instant::now());
        push_log(&e.logs, "stderr line".into());
        let cfg = e.cfg.clone();
        let mut pool = McpPool { entries: vec![e] };
        assert!(pool.status(&[cfg.clone()])[0].error.is_some());
        assert_eq!(pool.status(&[cfg.clone()])[0].logs, vec!["stderr line"]);
        pool.restart("srv");
        assert!(pool.entries[0].conn.is_none());
        assert!(pool.entries[0].error.is_none());
        assert!(pool.entries[0].failed_at.is_none());
        assert!(pool.entries[0].tools.is_empty());
        assert!(pool.status(&[cfg])[0].logs.is_empty());
    }

    #[test]
    fn http_sse_parsing_and_list_changed() {
        let tc = AtomicBool::new(false);
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"tools\":[]}}\n\n";
        let v = parse_http_rpc_body(sse, "text/event-stream", 7, &tc).unwrap();
        assert_eq!(v["id"], 7);
        assert!(tc.load(Ordering::Relaxed));
    }

    #[test]
    fn http_server_request_with_same_id_is_not_taken_as_response() {
        let tc = AtomicBool::new(false);
        // SSE: спершу запит сервера `ping` з тим самим id 3, далі справжня відповідь
        let sse = "data: {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"ok\":true}}\n\n";
        let v = parse_http_rpc_body(sse, "text/event-stream", 3, &tc).unwrap();
        assert_eq!(v["result"]["ok"], true);
        // JSON-batch теж
        let batch = r#"[{"jsonrpc":"2.0","id":"3","method":"roots/list"},{"jsonrpc":"2.0","id":3,"result":{"n":1}}]"#;
        assert_eq!(parse_http_rpc_body(batch, "application/json", 3, &tc).unwrap()["result"]["n"], 1);
        // лише запит — помилка, а не «відповідь»
        let only_req = "data: {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n\n";
        assert!(parse_http_rpc_body(only_req, "text/event-stream", 3, &tc).is_err());
    }

    #[test]
    fn http_header_secrets_are_redacted_from_errors_and_logs() {
        let srv = McpServer {
            name: "remote".into(),
            url: "http://127.0.0.1:1/mcp".into(),
            // перенос рядка в значенні: ureq повертає «invalid header 'Authorization: Bearer …'»
            headers: [("Authorization".to_string(), "Bearer tok-SECRET-123456\n".to_string())].into_iter().collect(),
            enabled: true,
            ..Default::default()
        };
        let logs = Arc::new(Mutex::new(VecDeque::new()));
        let err = McpConnection::spawn_with_logs(&srv, Arc::clone(&logs)).err().expect("must fail");
        assert!(!err.contains("SECRET"), "{err}");
        assert!(logs.lock().unwrap().iter().all(|l| !l.contains("SECRET")));
        let h: BTreeMap<String, String> = [("X-Api-Key".to_string(), "abcd1234efgh".to_string())].into_iter().collect();
        assert_eq!(redact_headers("MCP HTTP 401: bad key abcd1234efgh", &h), "MCP HTTP 401: bad key ***");
    }

    #[test]
    fn default_presets_include_expected_servers() {
        let presets = default_mcp_presets();
        let labels: Vec<&str> = presets.iter().map(|(l, _, _)| *l).collect();
        assert_eq!(labels, vec!["Playwright", "Context7", "Filesystem", "GitHub", "SQLite", "Fetch"]);
    }

    #[test]
    fn mcp_image_content_is_saved_and_emits_media_tag() {
        let png_bytes = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        // base64 of png_bytes = "iVBORw0KGgo="
        let res = json!({
            "content": [
                {"type": "text", "text": "Captured page"},
                {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
            ]
        });
        let out = text_of(&res);
        assert!(out.contains("Captured page"), "{out}");
        let start = out.find("[MEDIA:").expect("missing [MEDIA:] tag");
        let end = out[start..].find(']').expect("unclosed [MEDIA:] tag") + start;
        let path_str = &out[start + "[MEDIA:".len()..end];
        let p = std::path::Path::new(path_str);
        assert!(p.is_file(), "saved image should exist at {path_str}");
        assert_eq!(std::fs::read(p).unwrap(), png_bytes);
        let _ = std::fs::remove_file(p);
    }
}
