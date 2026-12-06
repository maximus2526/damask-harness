//! Міні mock MCP-сервер (stdio) для інтеграційних тестів Damask Harness.
//! Відповідає на initialize / tools/list / tools/call (тул "echo").
use std::io::{self, BufRead, Write};

fn main() {
    let stdin = io::stdin();
    let mut out = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(req) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else { continue };
        let method = req["method"].as_str().unwrap_or("");
        let result = match method {
            "initialize" => serde_json::json!({
                "protocolVersion": "2024-11-05",
                "serverInfo": {"name": "mcp-mock", "version": "0.0.0"}
            }),
            "tools/list" => serde_json::json!({"tools": [{
                "name": "echo",
                "description": "Повертає вхідний текст",
                "inputSchema": {
                    "type": "object",
                    "properties": {"msg": {"type": "string"}},
                    "required": ["msg"]
                }
            }]}),
            "tools/call" => {
                let msg = req["params"]["arguments"]["msg"].as_str().unwrap_or("");
                let text = format!("echo:{msg}");
                serde_json::json!({"content": [{"type": "text", "text": text}]})
            }
            _ => serde_json::json!({}),
        };
        let resp = serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result});
        let mut s = serde_json::to_string(&resp).unwrap();
        s.push('\n');
        if out.write_all(s.as_bytes()).is_err() {
            break;
        }
        let _ = out.flush();
    }
}
