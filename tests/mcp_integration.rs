//! Інтеграційний тест MCP-клієнта проти реального mock-сервера (src/bin/mcp_mock.rs).
use damask_harness::config::McpServer;
use damask_harness::mcp::{McpConnection, McpPool};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn mock() -> McpServer {
    McpServer { name: "mock".into(), command: env!("CARGO_BIN_EXE_mcp_mock").into(), args: vec![], enabled: true, ..Default::default() }
}

#[test]
fn spawn_mock_server_and_call_tool() {
    let mut conn = McpConnection::spawn(&mock()).expect("spawn mock MCP");
    let tools = conn.list_tools().expect("tools/list");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(tools[0].schema["type"], "object");
    let out = conn.call_tool("echo", json!({"msg": "hi"})).expect("tools/call");
    assert!(out.contains("echo:hi"), "{out}");
    drop(conn); // Drop вбиває дочірній процес
}

#[test]
fn pool_keeps_connection_between_calls() {
    let servers = vec![mock()];
    let mut pool = McpPool::default();
    pool.sync(&servers);
    let defs = pool.defs();
    assert_eq!(defs.len(), 1);
    let api = defs[0].function.name.clone();
    assert!(api.starts_with("mock"), "{api}");
    for i in 0..3 {
        let out = pool.call(&api, json!({"msg": format!("n{i}")})).expect("known tool");
        assert!(out.contains(&format!("echo:n{i}")), "{out}");
        pool.sync(&servers); // повторний sync не перезапускає сервер
    }
    assert_eq!(pool.status(&servers)[0].tools, 1);
    assert!(pool.call("nope__x", json!({})).is_none());
    // вимкнення сервера прибирає його з пулу
    let mut off = servers.clone();
    off[0].enabled = false;
    pool.sync(&off);
    assert!(pool.defs().is_empty());
}

fn extra_mock() -> McpServer {
    McpServer { args: vec!["--extra".into()], ..mock() }
}

#[test]
fn stop_during_call_keeps_server_alive() {
    let servers = vec![extra_mock()];
    let mut pool = McpPool::default();
    pool.sync(&servers);
    let defs = pool.defs();
    let name = |t: &str| defs.iter().map(|d| d.function.name.clone()).find(|n| n.ends_with(t)).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        c.store(true, Ordering::Relaxed);
    });
    let out = pool.call_with(&name("__slow"), json!({"msg": "x"}), Some(&cancel)).unwrap();
    assert_eq!(out, "ERROR: cancelled by user");
    // сервер не вбито і тули не сховано: наступний виклик іде в те саме з'єднання
    assert_eq!(pool.defs().len(), defs.len());
    assert!(pool.status(&servers)[0].error.is_none());
    let out = pool.call(&name("__echo"), json!({"msg": "after"})).unwrap();
    assert!(out.contains("echo:after"), "{out}");
}

#[test]
fn server_request_with_same_id_is_not_taken_as_response() {
    let mut conn = McpConnection::spawn(&extra_mock()).expect("spawn mock MCP");
    let out = conn.call_tool("ping_first", json!({})).expect("tools/call");
    assert!(out.contains("pong:true"), "{out}");
}

#[test]
fn json_rpc_error_does_not_kill_the_server() {
    let servers = vec![extra_mock()];
    let mut pool = McpPool::default();
    pool.sync(&servers);
    let defs = pool.defs();
    let name = |t: &str| defs.iter().map(|d| d.function.name.clone()).find(|n| n.ends_with(t)).unwrap();
    let out = pool.call(&name("__rpc_error"), json!({})).unwrap();
    assert!(out.starts_with("ERROR:") && out.contains("Invalid params"), "{out}");
    // з'єднання живе: без 30-секундної паузи і без прихованих тулів
    assert!(pool.status(&servers)[0].error.is_none());
    assert_eq!(pool.defs().len(), defs.len());
    let out = pool.call(&name("__echo"), json!({"msg": "still"})).unwrap();
    assert!(out.contains("echo:still"), "{out}");
}

/// Мінімальний Streamable-HTTP MCP-сервер на loopback. Записує (метод, заголовки) кожного POST.
fn http_mock() -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let seen = seen2.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head, body) = loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len = text[..h].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            break (text[..h].to_string(), text[h + 4..].to_string());
                        }
                    }
                };
                let req: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                let method = req["method"].as_str().unwrap_or("").to_string();
                seen.lock().unwrap().push((method.clone(), head));
                let id = req["id"].clone();
                let reply = |ct: &str, extra: &str, body: String| format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let resp = match method.as_str() {
                    "initialize" => reply("application/json", "Mcp-Session-Id: sess-1\r\n", json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2024-11-05"}}).to_string()),
                    "tools/list" => {
                        let t = |n: &str| json!({"name": n, "inputSchema": {"type": "object"}});
                        reply("application/json", "", json!({"jsonrpc":"2.0","id":id,"result":{"tools":[t("echo"), t("slow")]}}).to_string())
                    }
                    "tools/call" if req["params"]["name"] == "slow" => {
                        std::thread::sleep(Duration::from_secs(5));
                        return;
                    }
                    "tools/call" => {
                        // запит сервера з тим самим id перед відповіддю — не має сприйматися як результат
                        let ping = json!({"jsonrpc":"2.0","id":id,"method":"ping"});
                        let res = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":format!("echo:{}", req["params"]["arguments"]["msg"].as_str().unwrap_or(""))}]}});
                        reply("text/event-stream", "", format!("event: message\ndata: {ping}\n\nevent: message\ndata: {res}\n\n"))
                    }
                    _ => "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                };
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });
    (format!("http://127.0.0.1:{port}/mcp"), seen)
}

#[test]
fn http_transport_calls_tools_and_stop_sends_cancelled() {
    let (url, seen) = http_mock();
    let srv = McpServer {
        name: "web".into(),
        url,
        headers: [("Authorization".to_string(), "Bearer tok-123".to_string())].into_iter().collect(),
        enabled: true,
        ..Default::default()
    };
    let servers = vec![srv];
    let mut pool = McpPool::default();
    pool.sync(&servers);
    assert!(pool.status(&servers)[0].error.is_none(), "{:?}", pool.status(&servers)[0].error);
    let out = pool.call("web__echo", json!({"msg": "hi"})).unwrap();
    assert_eq!(out.trim(), "echo:hi");
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        c.store(true, Ordering::Relaxed);
    });
    let t0 = std::time::Instant::now();
    assert_eq!(pool.call_with("web__slow", json!({}), Some(&cancel)).unwrap(), "ERROR: cancelled by user");
    assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
    // сервер дізнається про скасування (фоновий POST)
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !seen.lock().unwrap().iter().any(|(m, _)| m == "notifications/cancelled") {
        assert!(std::time::Instant::now() < deadline, "notifications/cancelled was not sent");
        std::thread::sleep(Duration::from_millis(50));
    }
    // з'єднання лишилось, заголовки й сесія — у кожному запиті після initialize
    assert!(pool.call("web__echo", json!({"msg": "again"})).unwrap().contains("echo:again"));
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|(_, h)| h.contains("Authorization: Bearer tok-123")));
    assert!(seen.iter().filter(|(m, _)| m != "initialize").all(|(_, h)| h.to_ascii_lowercase().contains("mcp-session-id: sess-1")));
}

#[cfg(windows)]
#[test]
fn cmd_metacharacters_in_args_reach_the_server_verbatim() {
    // .cmd-обгортка в PATH, як npx.cmd / uvx.cmd
    let dir = std::env::temp_dir().join(format!("damask_mcp_path_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("damask-mock-wrap.cmd"), format!("@\"{}\" %*\r\n", env!("CARGO_BIN_EXE_mcp_mock"))).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&path).collect();
    dirs.push(dir.clone());
    std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());
    let args = vec!["--extra".to_string(), "a&b".into(), "x|y".into(), "%PATH%".into(), "has space".into()];
    let srv = McpServer { name: "wrap".into(), command: "damask-mock-wrap".into(), args: args.clone(), enabled: true, ..Default::default() };
    let mut conn = McpConnection::spawn(&srv).expect("spawn via .cmd");
    let out = conn.call_tool("argv", json!({})).expect("tools/call");
    assert_eq!(out.trim_end().lines().collect::<Vec<_>>(), args);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}
