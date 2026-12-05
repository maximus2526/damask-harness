use crate::config::McpServer;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

/// Одне повідомлення JSON-RPC, прочитане зі стандартного виводу сервера.
#[derive(Debug)]
pub struct RpcMessage(pub Value);

/// Кадрування: MCP stdio = JSON-RPC 2.0, одне повідомлення на рядок.
pub fn encode(msg: &Value) -> String {
    let mut s = serde_json::to_string(msg).unwrap();
    s.push('\n');
    s
}

/// Декодувати рядок у JSON; ignore-події (notifications, progress) → None.
pub fn decode(line: &str) -> Option<RpcMessage> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("method").is_some() && v.get("id").is_none() {
        return None; // notification
    }
    Some(RpcMessage(v))
}

pub struct McpConnection {
    child: Option<Child>,
    stdin: Box<dyn Write + Send>,
    stdout: BufReader<Box<dyn Read + Send>>,
    next_id: i64,
}

impl McpConnection {
    /// Запустити сервер і зробити handshake `initialize`.
    pub fn spawn(server: &McpServer) -> Result<McpConnection, String> {
        let mut child = Command::new(&server.command)
            .args(&server.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("не вдалося запустити '{}': {e}", server.command))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut conn = McpConnection {
            child: Some(child),
            stdin: Box::new(stdin),
            stdout: BufReader::new(Box::new(stdout)),
            next_id: 1,
        };
        let init = conn.request("initialize", json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "mk-harness", "version": "0.1.0"}
        }))?;
        // request() вже повертає result або Err при error-відповіді
        if !init.is_object() {
            return Err("initialize повернув дивний формат".into());
        }
        let _ = conn.notify("notifications/initialized", json!({}));
        Ok(conn)
    }

    fn read_message(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("MCP-сервер закрив stdin".into());
            }
            if let Some(RpcMessage(v)) = decode(&line) {
                return Ok(v);
            }
        }
    }

    /// Версія для тестів: довільні stdin/stdout замість процесу.
    #[cfg(test)]
    fn from_io(stdin: Box<dyn Write + Send>, stdout: Box<dyn Read + Send>) -> McpConnection {
        McpConnection {
            child: None,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.stdin
            .write_all(encode(&msg).as_bytes())
            .map_err(|e| format!("запис у stdin сервера: {e}"))?;
        self.stdin.flush().ok();
        let resp = self.read_message()?;
        if resp.get("error").is_some() {
            return Err(format!("MCP-помилка: {}", resp["error"]));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        self.stdin
            .write_all(encode(&msg).as_bytes())
            .map_err(|e| format!("запис у stdin сервера: {e}"))?;
        self.stdin.flush().ok();
        Ok(())
    }

    /// Список інструментів сервера: [(prefixed_name, original_name, schema)].
    pub fn list_tools(&mut self, prefix: &str) -> Result<Vec<(String, String, Value)>, String> {
        let result = self.request("tools/list", json!({}))?;
        let mut out = Vec::new();
        if let Some(tools) = result.get("tools").and_then(|t| t.as_array()) {
            for t in tools {
                let name = t["name"].as_str().unwrap_or_default().to_string();
                if name.is_empty() {
                    continue;
                }
                let prefixed = format!("{prefix}{name}");
                let schema = t.get("inputSchema").cloned().unwrap_or(json!({"type":"object"}));
                out.push((prefixed, name, schema));
            }
        }
        Ok(out)
    }

    /// Викликати інструмент сервера. Повертає текст (content[] → concat) або помилку.
    pub fn call_tool(&mut self, original_name: &str, args: Value) -> Result<String, String> {
        let result = self.request(
            "tools/call",
            json!({"name": original_name, "arguments": args}),
        )?;
        if result.get("isError").and_then(|e| e.as_bool()) == Some(true) {
            return Ok(text_of(&result));
        }
        Ok(text_of(&result))
    }

    pub fn into_child(self) -> Option<Child> {
        self.child
    }
}

fn text_of(result: &Value) -> String {
    let mut out = String::new();
    if let Some(items) = result.get("content").and_then(|c| c.as_array()) {
        for item in items {
            if item["type"].as_str() == Some("text") {
                if let Some(t) = item["text"].as_str() {
                    out.push_str(t);
                    out.push('\n');
                }
            }
        }
    }
    if out.trim().is_empty() {
        serde_json::to_string_pretty(result).unwrap_or_default()
    } else {
        out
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
        let RpcMessage(back) = decode(&line).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn notifications_are_ignored() {
        assert!(decode(r#"{"jsonrpc":"2.0","method":"notes/progress"}"#).is_none());
        assert!(decode("").is_none());
        assert!(decode("не json").is_none());
        assert!(decode(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#).is_some());
    }
}
