//! Інтеграційний тест MCP-клієнта проти реального mock-сервера (src/bin/mcp_mock.rs).
use damask_harness::config::McpServer;
use damask_harness::mcp::{McpConnection, McpPool};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
