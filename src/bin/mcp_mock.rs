//! Міні mock MCP-сервер (stdio) для інтеграційних тестів Damask Harness.
//! Відповідає на initialize / tools/list / tools/call (тул "echo").
//! З аргументом `--extra` додатково має тули:
//! - "argv" — повертає свої аргументи командного рядка (по одному на рядок);
//! - "slow" — ніколи не відповідає (перевірка «Стоп»);
//! - "ping_first" — спершу шле клієнту запит `ping` з тим самим id, що й виклик, і чекає відповідь;
//! - "rpc_error" — відповідає JSON-RPC-помилкою (-32602), сервер лишається живим.
use std::io::{self, BufRead, Write};

fn send(out: &mut io::Stdout, v: &serde_json::Value) -> bool {
    let mut s = serde_json::to_string(v).unwrap();
    s.push('\n');
    out.write_all(s.as_bytes()).is_ok() && out.flush().is_ok()
}

fn tool(name: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "description": "Повертає вхідний текст",
        "inputSchema": {
            "type": "object",
            "properties": {"msg": {"type": "string"}},
            "required": ["msg"]
        }
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let extra = args.iter().any(|a| a == "--extra");
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut out = io::stdout();
    while let Some(Ok(line)) = lines.next() {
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
            "tools/list" => {
                let mut tools = vec![tool("echo")];
                if extra {
                    tools.extend(["argv", "slow", "ping_first", "rpc_error"].map(tool));
                }
                serde_json::json!({ "tools": tools })
            }
            "tools/call" => {
                let text = match req["params"]["name"].as_str().unwrap_or("") {
                    "argv" => args.join("\n"),
                    "slow" => continue,
                    "rpc_error" => {
                        let err = serde_json::json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "Invalid params"}});
                        if !send(&mut out, &err) {
                            break;
                        }
                        continue;
                    }
                    "ping_first" => {
                        // запит сервера до клієнта з тим самим id, що й виклик
                        if !send(&mut out, &serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "ping"})) {
                            break;
                        }
                        let answer = lines.next().and_then(|l| l.ok()).unwrap_or_default();
                        let ok = serde_json::from_str::<serde_json::Value>(&answer).map(|v| v["id"] == id && v["result"].is_object()).unwrap_or(false);
                        format!("pong:{ok}")
                    }
                    _ => format!("echo:{}", req["params"]["arguments"]["msg"].as_str().unwrap_or("")),
                };
                serde_json::json!({"content": [{"type": "text", "text": text}]})
            }
            _ => serde_json::json!({}),
        };
        if !send(&mut out, &serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result})) {
            break;
        }
    }
}
