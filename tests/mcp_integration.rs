//! Інтеграційний тест MCP-клієнта проти реального mock-сервера (src/bin/mcp_mock.rs).
use damask_harness::config::McpServer;
use damask_harness::mcp::{McpConnection, McpPool};
use serde_json::json;

fn mock() -> McpServer {
    McpServer { name: "mock".into(), command: env!("CARGO_BIN_EXE_mcp_mock").into(), args: vec![], enabled: true }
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
