use crate::config::{ApiSettings, ThinkingLevel};
use serde::{Deserialize, Serialize};
use std::io::BufReader;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// Частина мультимодального content (OpenAI v1 content-parts).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text { text: String },
    #[serde(rename = "image_url")]
    ImageUrl { image_url: ImageUrl },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ImageUrl {
    pub url: String,
}

/// Content повідомлення: простий текст або частини (текст + зображення).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Content {
    Text(String),
    Parts(Vec<Part>),
}

impl From<&str> for Content {
    fn from(s: &str) -> Content {
        Content::Text(s.into())
    }
}
impl From<String> for Content {
    fn from(s: String) -> Content {
        Content::Text(s)
    }
}
impl Content {
    /// Текст + список зображень (data-URL) → Parts, якщо є зображення.
    pub fn media(text: &str, images: &[String]) -> Content {
        if images.is_empty() {
            return Content::Text(text.into());
        }
        let mut parts = vec![Part::Text { text: text.into() }];
        for u in images {
            parts.push(Part::ImageUrl { image_url: ImageUrl { url: u.clone() } });
        }
        Content::Parts(parts)
    }
    /// Текст content (для логів/історії GUI).
    pub fn as_text(&self) -> String {
        match self {
            Content::Text(s) => s.clone(),
            Content::Parts(ps) => ps
                .iter()
                .filter_map(|p| match p {
                    Part::Text { text } => Some(text.as_str()),
                    Part::ImageUrl { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
    pub fn image_count(&self) -> usize {
        match self {
            Content::Parts(ps) => ps
                .iter()
                .filter(|p| matches!(p, Part::ImageUrl { .. }))
                .count(),
            Content::Text(_) => 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Message {
    pub role: String,
    pub content: Content,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool_calls: Option<Vec<ToolCallMsg>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool_call_id: Option<String>,
}

impl Message {
    pub fn system(s: &str) -> Message {
        Message { role: "system".into(), content: s.into(), tool_calls: None, tool_call_id: None }
    }
    pub fn user(s: &str) -> Message {
        Message { role: "user".into(), content: s.into(), tool_calls: None, tool_call_id: None }
    }
    /// Користувацьке повідомлення з текстом і зображеннями (data-URL).
    pub fn user_media(text: &str, images: &[String]) -> Message {
        Message {
            role: "user".into(),
            content: Content::media(text, images),
            tool_calls: None,
            tool_call_id: None,
        }
    }
    pub fn tool(call_id: &str, content: &str) -> Message {
        Message {
            role: "tool".into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
        }
    }
    pub fn assistant(content: &str, tool_calls: Option<Vec<ToolCallMsg>>) -> Message {
        Message { role: "assistant".into(), content: content.into(), tool_calls, tool_call_id: None }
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

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolCallMsg {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionCall,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

/// Цільова конфігурація чату (API + модель + рівень мислення).
pub struct ChatTarget<'a> {
    pub api: &'a ApiSettings,
    pub model: &'a str,
    pub thinking: ThinkingLevel,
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
    fn from(t: &ChatTarget<'a>, messages: &'a [Message], tools: Option<Vec<ToolDef>>) -> ChatRequest<'a> {
        let tool_choice = tools.as_ref().map(|_| "auto");
        ChatRequest {
            model: t.model,
            messages,
            stream: true,
            reasoning_effort: match t.thinking {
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
    t: &ChatTarget,
    messages: &[Message],
    tools: Option<Vec<ToolDef>>,
    mut on_delta: Option<&mut dyn FnMut(String)>,
) -> Result<(String, Vec<ToolCall>), String> {
    let url = format!("{}/chat/completions", t.api.base_url.trim_end_matches('/'));
    let body = serde_json::to_string(&ChatRequest::from(t, messages, tools)).unwrap();
    let agent = ureq::AgentBuilder::new()
        .timeout_read(std::time::Duration::from_secs(300))
        .timeout_write(std::time::Duration::from_secs(30))
        .build();
    let mut req = agent.post(&url);
    if !t.api.api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", t.api.api_key));
    }
    let resp = req
        .set("Content-Type", "application/json")
        .send_string(&body)
        .map_err(|e| format!("Помилка запиту до {}: {e}", t.api.base_url))?;
    let mut reader = BufReader::new(resp.into_reader());
    let mut acc = StreamAccumulator::default();
    let mut last = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        let n = std::io::BufRead::read_line(&mut reader, &mut line)
            .map_err(|e| format!("Помилка читання стріму: {e}"))?;
        if n == 0 {
            break;
        }
        feed_sse(&mut acc, &line);
        if let Some(cb) = on_delta.as_deref_mut() {
            if acc.content.len() > last {
                cb(acc.content[last..].to_string());
                last = acc.content.len();
            }
        }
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

/// MIME за розширенням (тільки типові медіа для моделей).
pub fn image_mime(path: &str) -> Option<&'static str> {
    let p = path.to_ascii_lowercase();
    for ext in [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"] {
        if p.ends_with(ext) {
            return Some(match ext {
                ".png" => "image/png",
                ".jpg" | ".jpeg" => "image/jpeg",
                ".gif" => "image/gif",
                ".webp" => "image/webp",
                _ => "image/bmp",
            });
        }
    }
    None
}

/// Менший base64-енкодер без зовнішніх залежностей.
fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Файл → data-URL (`data:<mime>;base64,...`) для image_url частин.
pub fn image_data_url(path: &str) -> Option<String> {
    let mime = image_mime(path)?;
    let bytes = std::fs::read(path).ok()?;
    Some(format!("data:{mime};base64,{}", b64(&bytes)))
}

#[cfg(test)]
mod media_tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foob"), "Zm9vYg==");
    }

    #[test]
    fn media_content_serializes_to_parts_with_image_url() {
        let m = Message::user_media("подивись", &["data:image/png;base64,AAA".into()]);
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["role"], "user");
        assert_eq!(v["content"][0]["type"], "text");
        assert_eq!(v["content"][0]["text"], "подивись");
        assert_eq!(v["content"][1]["type"], "image_url");
        assert!(v["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        // text-only content лишається звичайним рядком (сумісність із v1)
        let t = Message::user("просто текст");
        assert_eq!(serde_json::to_value(&t).unwrap()["content"], "просто текст");
    }

    #[test]
    fn image_data_url_from_tmp_file() {
        let dir = std::env::temp_dir();
        let p = dir.join("mk_harness_test_pic.png");
        std::fs::write(&p, b"fakepng").unwrap();
        let url = image_data_url(p.to_str().unwrap()).expect("data url");
        assert!(url.starts_with("data:image/png;base64,"));
        assert_eq!(image_data_url("x.txt"), None);
        std::fs::remove_file(&p).ok();
    }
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
        let api = ApiSettings { base_url: "http://x/v1".into(), api_key: String::new() };
        let t = ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::Low };
        let defs = tool_defs(&[("bash", "run", serde_json::json!({"type":"object"}))]);
        let msgs = [Message::user("hi")];
        let req = ChatRequest::from(&t, &msgs, Some(defs));
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["reasoning_effort"], "low");
        assert_eq!(v["tool_choice"], "auto");
        assert_eq!(v["tools"][0]["function"]["name"], "bash");
        assert!(v["stream"].as_bool().unwrap());
    }

    #[test]
    fn no_tools_means_reasoning_none_field_omitted() {
        let api = ApiSettings::default();
        let t = ChatTarget { api: &api, model: "m", thinking: crate::config::ThinkingLevel::None };
        let msgs = [Message::user("hi")];
        let req = ChatRequest::from(&t, &msgs, None);
        let v = serde_json::to_value(&req).unwrap();
        assert!(v.get("reasoning_effort").is_none());
        assert!(v.get("tools").is_none());
    }
}
