//! Інтеграційний тест MCP-клієнта проти реального mock-сервера (src/bin/mcp_mock.rs).
use mk_harness::config::McpServer;
use mk_harness::mcp::McpConnection;
use serde_json::json;

#[test]
fn spawn_mock_server_and_call_tool() {
    let exe = env!("CARGO_BIN_EXE_mcp_mock");
    let server = McpServer {
        name: "mock".into(),
        command: exe.into(),
        args: vec![],
        enabled: true,
    };
    let mut conn = McpConnection::spawn(&server).expect("spawn mock MCP");
    let tools = conn.list_tools("mock__").expect("tools/list");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].0, "mock__echo");
    assert_eq!(tools[0].1, "echo");
    assert_eq!(tools[0].2["type"], "object");
    let out = conn.call_tool("echo", json!({"msg": "hi"})).expect("tools/call");
    assert!(out.contains("echo:hi"), "{out}");
    drop(conn.into_child());
}
