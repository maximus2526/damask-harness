use crate::config::{Config, ThinkingLevel};
use serde::{Deserialize, Serialize};
use std::io::BufReader;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCallMsg>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolCallMsg {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: FunctionCall,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

impl Message {
    pub fn system(s: &str) -> Message {
        Message { role: "system", content: s.into(), tool_calls: None, tool_call_id: None }
    }
    pub fn user(s: &str) -> Message {
        Message { role: "user", content: s.into(), tool_calls: None, tool_call_id: None }
    }
    pub fn tool(call_id: &str, content: &str) -> Message {
        Message {
            role: "tool",
            content: content.into(),
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ToolDef {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: ToolFnDef,
}

#[derive(Serialize, Clone)]
pub struct ToolFnDef {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: serde_json::Value,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: &'a [Message],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<ToolDef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
    temperature: f32,
}

impl<'a> ChatRequest<'a> {
    fn from(cfg: &'a Config, messages: &'a [Message], tools: Option<Vec<ToolDef>>) -> ChatRequest<'a> {
        let tool_choice = tools.as_ref().map(|_| "auto");
        ChatRequest {
            model: &cfg.model,
            messages,
            stream: true,
            reasoning_effort: match cfg.thinking {
                ThinkingLevel::None => None,
                lv => Some(lv.as_str()),
            },
            tools,
            tool_choice,
            temperature: 0.2,
        }
    }
}

/// Проміжний результат стріму: асинкація тексту та tool-викликів.
#[derive(Default, Debug)]
pub struct StreamAccumulator {
    pub content: String,
    /// id → (name, arguments)
    pub calls: Vec<(String, String, String)>,
}

/// Парсить один SSE-рядок (`data: {...}` або `[DONE]`).
/// Повертає false, якщо рядок не-дані.
pub fn feed_sse(acc: &mut StreamAccumulator, line: &str) -> bool {
    let Some(data) = line.strip_prefix("data:").map(|s| s.trim()) else {
        return false;
    };
    if data == "[DONE]" || data.is_empty() {
        return false;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    let Some(delta) = v.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("delta")) else {
        return false;
    };
    if let Some(text) = delta.get("content").and_then(|t| t.as_str()) {
        acc.content.push_str(text);
    }
    if let Some(calls) = delta.get("tool_calls").and_then(|t| t.as_array()) {
        for c in calls {
            let idx = c.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
            while acc.calls.len() <= idx {
                acc.calls.push((String::new(), String::new(), String::new()));
            }
            if let Some(id) = c.get("id").and_then(|i| i.as_str()) {
                if !id.is_empty() { acc.calls[idx].0 = id.to_string(); }
            }
            if let Some(fc) = c.get("function") {
                if let Some(n) = fc.get("name").and_then(|n| n.as_str()) {
                    acc.calls[idx].1.push_str(n);
                }
                if let Some(a) = fc.get("arguments").and_then(|a| a.as_str()) {
                    acc.calls[idx].2.push_str(a);
                }
            }
        }
    }
    true
}

impl StreamAccumulator {
    pub fn into_tool_calls(&self) -> Vec<ToolCall> {
        self.calls
            .iter()
            .filter(|(id, _, _)| !id.is_empty())
            .map(|(id, name, args)| ToolCall {
                id: id.clone(),
                name: name.clone(),
                arguments: args.clone(),
            })
            .collect()
    }
}

/// Блокуючий стрім-чат через v1/chat/completions. Повертає текст + tool-виклики.
pub fn stream_chat(
    cfg: &Config,
    messages: &[Message],
    tools: Option<Vec<ToolDef>>,
) -> Result<(String, Vec<ToolCall>), String> {
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let body = serde_json::to_string(&ChatRequest::from(cfg, messages, tools)).unwrap();
    let agent = ureq::AgentBuilder::new()
        .timeout_read(std::time::Duration::from_secs(300))
        .timeout_write(std::time::Duration::from_secs(30))
        .build();
    let mut req = agent.post(&url);
    if !cfg.api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", cfg.api_key));
    }
    let resp = req
        .set("Content-Type", "application/json")
        .send_string(&body)
        .map_err(|e| format!("Помилка запиту до {}: {e}", cfg.base_url))?;
    let mut reader = BufReader::new(resp.into_reader());
    let mut acc = StreamAccumulator::default();
    let mut line = String::new();
    loop {
        line.clear();
        let n = std::io::BufRead::read_line(&mut reader, &mut line)
            .map_err(|e| format!("Помилка читання стріму: {e}"))?;
        if n == 0 {
            break;
        }
        feed_sse(&mut acc, &line);
    }
    let calls = acc.into_tool_calls();
    Ok((acc.content, calls))
}

pub fn tool_defs(defs: &[(&'static str, &'static str, serde_json::Value)]) -> Vec<ToolDef> {
    defs.iter()
        .map(|(name, desc, params)| ToolDef {
            kind: "function",
            function: ToolFnDef { name, description: desc, parameters: params.clone() },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_accumulates_content_and_tool_calls() {
        let mut acc = StreamAccumulator::default();
        assert!(!feed_sse(&mut acc, ": keep-alive"));
        assert!(feed_sse(&mut acc, r#"data: {"choices":[{"delta":{"content":"привіт "}}]}"#));
        assert!(feed_sse(&mut acc, r#"data: {"choices":[{"delta":{"content":"!"}}]}"#));
        assert!(!feed_sse(&mut acc, "data: [DONE]"));
        assert_eq!(acc.content, "привіт !");
        assert!(acc.into_tool_calls().is_empty());
    }

    #[test]
    fn sse_tool_call_chunks_merge() {
        let mut acc = StreamAccumulator::default();
        feed_sse(&mut acc, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{\"cmd\":"}}]}}]}"#);
        feed_sse(&mut acc, r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#);
        let calls = acc.into_tool_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].name, "bash");
        assert_eq!(calls[0].arguments, "{\"cmd\":\"ls\"}");
    }

    #[test]
    fn request_includes_reasoning_effort_and_tools() {
        let cfg = Config {
            base_url: "http://x/v1".into(),
            model: "m".into(),
            thinking: crate::config::ThinkingLevel::Low,
            ..Default::default()
        };
        let defs = tool_defs(&[("bash", "run", serde_json::json!({"type":"object"}))]);
        let msgs = [Message::user("hi")];
        let req = ChatRequest::from(&cfg, &msgs, Some(defs));
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["reasoning_effort"], "low");
        assert_eq!(v["tool_choice"], "auto");
        assert_eq!(v["tools"][0]["function"]["name"], "bash");
        assert!(v["stream"].as_bool().unwrap());
    }

    #[test]
    fn no_tools_means_no_reasoning_none_field_omitted() {
        let cfg = Config {
            thinking: crate::config::ThinkingLevel::None,
            ..Default::default()
        };
        let msgs = [Message::user("hi")];
        let req = ChatRequest::from(&cfg, &msgs, None);
        let v = serde_json::to_value(&req).unwrap();
        assert!(v.get("reasoning_effort").is_none());
        assert!(v.get("tools").is_none());
    }
}
