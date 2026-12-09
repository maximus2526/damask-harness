//! OpenAI-сумісний клієнт (llama.cpp, LM Studio, Ollama, vLLM): стрімінг SSE,
//! tool calls, reasoning (`reasoning_content` або `<think>`), облік токенів.
use crate::config::{ApiSettings, ThinkingLevel};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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
    /// Текст content (без зображень).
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
    pub fn text_len(&self) -> usize {
        match self {
            Content::Text(s) => s.len(),
            Content::Parts(ps) => ps
                .iter()
                .map(|p| match p {
                    Part::Text { text } => text.len(),
                    Part::ImageUrl { .. } => 0,
                })
                .sum(),
        }
    }
    pub fn image_count(&self) -> usize {
        match self {
            Content::Parts(ps) => ps.iter().filter(|p| matches!(p, Part::ImageUrl { .. })).count(),
            Content::Text(_) => 0,
        }
    }
    /// Прибрати зображення (заміна текстовою міткою) — економія контексту/диска.
    pub fn without_images(&self) -> Content {
        match self {
            Content::Text(_) => self.clone(),
            Content::Parts(_) => {
                let n = self.image_count();
                let t = self.as_text();
                Content::Text(if n > 0 { format!("{t}\n[{n} зображ. прибрано з контексту]") } else { t })
            }
        }
    }
}

/// Повідомлення історії. Поля `reasoning/ms/name/auto` — лише для GUI і
/// **ніколи не надсилаються моделі** (див. [`ApiMessage`]).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Message {
    pub role: String,
    pub content: Content,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool_calls: Option<Vec<ToolCallMsg>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool_call_id: Option<String>,
    /// Міркування моделі (показ у GUI; у модель не повертається — економія контексту).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reasoning: Option<String>,
    /// Тривалість: для тула — виконання, для асистента — генерація (мс).
    #[serde(skip_serializing_if = "is_zero", default)]
    pub ms: u64,
    /// Ім'я тула (для tool-повідомлень).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    /// Службове повідомлення, згенероване харнесом (автономний режим).
    #[serde(skip_serializing_if = "is_false", default)]
    pub auto: bool,
    /// Ідентифікатор контрольної точки ходу (для «Відкотити»), лише на user-повідомленнях.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub cp: u64,
    /// Швидкість обробки промпту (prefill), ток/с — показ під відповіддю.
    #[serde(skip_serializing_if = "is_zero_f", default)]
    pub pp: f32,
    /// Швидкість генерації (decode), ток/с.
    #[serde(skip_serializing_if = "is_zero_f", default)]
    pub tg: f32,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}
fn is_zero_f(v: &f32) -> bool {
    *v == 0.0
}
fn is_false(v: &bool) -> bool {
    !*v
}

impl Message {
    fn base(role: &str, content: Content) -> Message {
        Message {
            role: role.into(),
            content,
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
            ms: 0,
            name: None,
            auto: false,
            cp: 0,
            pp: 0.0,
            tg: 0.0,
        }
    }
    pub fn system(s: &str) -> Message {
        Message::base("system", s.into())
    }
    pub fn user(s: &str) -> Message {
        Message::base("user", s.into())
    }
    /// Службове user-повідомлення харнесу (у GUI — як системний рядок).
    pub fn auto_user(s: &str) -> Message {
        let mut m = Message::base("user", s.into());
        m.auto = true;
        m
    }
    /// Користувацьке повідомлення з текстом і зображеннями (data-URL).
    pub fn user_media(text: &str, images: &[String]) -> Message {
        Message::base("user", Content::media(text, images))
    }
    pub fn tool(call_id: &str, content: &str) -> Message {
        let mut m = Message::base("tool", content.into());
        m.tool_call_id = Some(call_id.into());
        m
    }
    pub fn assistant(content: &str, tool_calls: Option<Vec<ToolCallMsg>>) -> Message {
        let mut m = Message::base("assistant", content.into());
        m.tool_calls = tool_calls;
        m
    }
}

/// Дротова форма повідомлення: тільки поля, які розуміє API.
#[derive(Serialize)]
pub struct ApiMessage<'a> {
    role: &'a str,
    content: &'a Content,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<&'a Vec<ToolCallMsg>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a String>,
}

impl<'a> From<&'a Message> for ApiMessage<'a> {
    fn from(m: &'a Message) -> Self {
        ApiMessage {
            role: &m.role,
            content: &m.content,
            tool_calls: m.tool_calls.as_ref().filter(|c| !c.is_empty()),
            tool_call_id: m.tool_call_id.as_ref(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct ToolDef {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: ToolFnDef,
}

#[derive(Serialize, Clone, Debug)]
pub struct ToolFnDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

impl ToolDef {
    pub fn new(name: &str, description: &str, parameters: serde_json::Value) -> ToolDef {
        ToolDef {
            kind: "function",
            function: ToolFnDef { name: name.into(), description: description.into(), parameters },
        }
    }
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

/// Перевіряє, чи вказує URL на локальний або приватний сервер (localhost, loopback, RFC1918).
pub fn is_local_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
        .unwrap_or(&lower);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => &authority[1..end],
            None => authority,
        }
    } else if authority.parse::<std::net::Ipv6Addr>().is_ok() {
        authority
    } else {
        authority.split(':').next().unwrap_or("")
    };
    // діапазони перевіряємо лише для справжніх IP: «10.example.com» — це хмарний хост, не LAN
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified();
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        // ::1, :: і ULA fc00::/7
        return ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00;
    }
    host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host == "host.docker.internal"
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
    messages: Vec<ApiMessage<'a>>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    /// Qwen3/QwQ-шаблони llama.cpp: вимкнути мислення, коли рівень = None.
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_template_kwargs: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [ToolDef]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
    temperature: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

impl<'a> ChatRequest<'a> {
    fn build(t: &ChatTarget<'a>, messages: &'a [Message], tools: Option<&'a [ToolDef]>) -> ChatRequest<'a> {
        Self::build_with_compat(t, messages, tools, false)
    }

    fn build_with_compat(t: &ChatTarget<'a>, messages: &'a [Message], tools: Option<&'a [ToolDef]>, compat: bool) -> ChatRequest<'a> {
        let tools = tools.filter(|t| !t.is_empty());
        ChatRequest {
            model: t.model,
            messages: messages.iter().map(ApiMessage::from).collect(),
            stream: true,
            stream_options: (!compat).then(|| serde_json::json!({"include_usage": true})),
            reasoning_effort: if compat {
                None
            } else {
                match t.thinking {
                    ThinkingLevel::None => None,
                    lv => Some(lv.as_str()),
                }
            },
            chat_template_kwargs: if !compat && t.thinking == ThinkingLevel::None && is_local_url(&t.api.base_url) {
                Some(serde_json::json!({"enable_thinking": false}))
            } else {
                None
            },
            tool_choice: tools.map(|_| "auto"),
            tools,
            temperature: t.api.temperature,
            max_tokens: (t.api.max_out_tokens > 0).then_some(t.api.max_out_tokens),
        }
    }
}

/// Подія стріму для GUI.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Text(String),
    Reasoning(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
}

/// Результат одного виклику моделі.
#[derive(Debug, Default, Clone)]
pub struct ChatResult {
    pub content: String,
    pub reasoning: String,
    pub calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
    /// Токенів/с генерації (якщо сервер дав usage).
    pub tps: f32,
    /// Швидкість prefill, ток/с (з timings сервера або оцінка за часом до першого токена).
    pub pp: f32,
    pub gen_ms: u64,
    /// Перервано користувачем (вміст — частковий).
    pub cancelled: bool,
}

impl ChatResult {
    pub fn text(s: &str) -> ChatResult {
        ChatResult { content: s.into(), ..Default::default() }
    }
    pub fn tools(calls: Vec<ToolCall>) -> ChatResult {
        ChatResult { calls, ..Default::default() }
    }
}

/// Розділяє `<think>…</think>` у текстовому потоці (теги можуть рватися між чанками).
#[derive(Default, Debug)]
pub struct ThinkSplit {
    inside: bool,
    pending: String,
}

impl ThinkSplit {
    /// Повертає (відповідь, міркування) для чергового шматка.
    pub fn push(&mut self, chunk: &str) -> (String, String) {
        let mut s = std::mem::take(&mut self.pending);
        s.push_str(chunk);
        let (mut out, mut think) = (String::new(), String::new());
        loop {
            let tag = if self.inside { "</think>" } else { "<think>" };
            if let Some(i) = s.find(tag) {
                let target = if self.inside { &mut think } else { &mut out };
                target.push_str(&s[..i]);
                s = s[i + tag.len()..].to_string();
                self.inside = !self.inside;
            } else {
                let keep = partial_suffix(&s, tag);
                let cut = s.len() - keep;
                let target = if self.inside { &mut think } else { &mut out };
                target.push_str(&s[..cut]);
                self.pending = s[cut..].to_string();
                break;
            }
        }
        (out, think)
    }
    /// Залишок буфера наприкінці стріму.
    pub fn finish(&mut self) -> (String, String) {
        let rest = std::mem::take(&mut self.pending);
        if self.inside {
            (String::new(), rest)
        } else {
            (rest, String::new())
        }
    }
}

/// Найдовший суфікс `s`, що є префіксом `tag` (частковий тег на межі чанка).
fn partial_suffix(s: &str, tag: &str) -> usize {
    (1..tag.len()).rev().find(|&k| s.ends_with(&tag[..k])).unwrap_or(0)
}

/// Акумулятор SSE-стріму.
#[derive(Default, Debug)]
pub struct StreamAccumulator {
    pub content: String,
    pub reasoning: String,
    /// (id, name, arguments) за індексом tool call.
    pub calls: Vec<(String, String, String)>,
    pub usage: Option<Usage>,
    /// llama.cpp `timings`: (prompt_per_second, predicted_per_second).
    pub timings: Option<(f32, f32)>,
    /// Помилка, яку сервер передав у стрімі (`error:` або `data: {"error":…}`).
    pub error: Option<String>,
    split: ThinkSplit,
    /// Чи був хоч один валідний `data:`-рядок (інакше відповідь — не SSE).
    saw_data: bool,
    /// Рядки поза SSE (сервер проігнорував `stream: true` і віддав звичайний JSON).
    raw: String,
}

/// Межа кількості паралельних tool calls (захист від `index` на кшталт 10^18).
const MAX_CALLS: usize = 128;
/// Скільки байтів не-SSE відповіді зберігаємо для розбору.
const MAX_RAW: usize = 1 << 20;

/// Текст помилки з JSON сервера: `{"error":{"message":…}}`, `{"message":…}` або рядок.
fn error_text(v: &serde_json::Value) -> String {
    let e = v.get("error").filter(|e| !e.is_null()).unwrap_or(v);
    match e.get("message").and_then(|m| m.as_str()).or_else(|| e.as_str()) {
        Some(m) => m.to_string(),
        None => e.to_string(),
    }
}

impl StreamAccumulator {
    /// Парсить один SSE-рядок. Повертає нові шматки для GUI.
    pub fn feed(&mut self, line: &str) -> Vec<StreamEvent> {
        let mut evs = Vec::new();
        let t = line.trim();
        // llama.cpp шле помилку посеред стріму як `error: {…}`
        if let Some(e) = t.strip_prefix("error:").map(|s| s.trim()) {
            self.error = Some(serde_json::from_str::<serde_json::Value>(e).map(|v| error_text(&v)).unwrap_or_else(|_| e.to_string()));
            return evs;
        }
        let Some(data) = t.strip_prefix("data:").map(|s| s.trim()) else {
            let sse = t.is_empty() || t.starts_with(':') || ["event:", "id:", "retry:"].iter().any(|p| t.starts_with(p));
            if !sse && self.raw.len() < MAX_RAW {
                self.raw.push_str(line);
                self.raw.push('\n');
            }
            return evs;
        };
        if data == "[DONE]" || data.is_empty() {
            return evs;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
            return evs;
        };
        self.saw_data = true;
        if v.get("error").is_some_and(|e| !e.is_null()) {
            self.error = Some(error_text(&v));
            return evs;
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let g = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            self.usage = Some(Usage { prompt_tokens: g("prompt_tokens"), completion_tokens: g("completion_tokens") });
        }
        if let Some(t) = v.get("timings").filter(|t| t.is_object()) {
            let g = |k: &str| t.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
            self.timings = Some((g("prompt_per_second"), g("predicted_per_second")));
        }
        let Some(delta) = v.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("delta")) else {
            return evs;
        };
        for key in ["reasoning_content", "reasoning"] {
            if let Some(r) = delta.get(key).and_then(|t| t.as_str()).filter(|s| !s.is_empty()) {
                self.reasoning.push_str(r);
                evs.push(StreamEvent::Reasoning(r.to_string()));
                break;
            }
        }
        if let Some(text) = delta.get("content").and_then(|t| t.as_str()) {
            let (out, think) = self.split.push(text);
            self.push_split(out, think, &mut evs);
        }
        if let Some(calls) = delta.get("tool_calls").and_then(|t| t.as_array()) {
            for c in calls {
                let id = c.get("id").and_then(|i| i.as_str()).filter(|s| !s.is_empty());
                let named = c.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str()).is_some_and(|n| !n.is_empty());
                let idx = match c.get("index").and_then(|i| i.as_u64()) {
                    Some(i) => i.min(MAX_CALLS as u64) as usize,
                    // без `index` (деякі сервери): новий id або нове ім'я — наступний виклик, інакше продовження останнього
                    None => match self.calls.last() {
                        None => 0,
                        Some((lid, lname, _)) => {
                            let new = match id {
                                Some(id) => !lid.is_empty() && lid != id,
                                None => named && !lname.is_empty(),
                            };
                            self.calls.len() - usize::from(!new)
                        }
                    },
                };
                if idx >= MAX_CALLS {
                    continue;
                }
                while self.calls.len() <= idx {
                    self.calls.push(Default::default());
                }
                if let Some(id) = id {
                    self.calls[idx].0 = id.to_string();
                }
                if let Some(fc) = c.get("function") {
                    if let Some(n) = fc.get("name").and_then(|n| n.as_str()) {
                        self.calls[idx].1.push_str(n);
                    }
                    if let Some(a) = fc.get("arguments").and_then(|a| a.as_str()) {
                        self.calls[idx].2.push_str(a);
                    }
                }
            }
        }
        evs
    }

    fn push_split(&mut self, out: String, think: String, evs: &mut Vec<StreamEvent>) {
        if !think.is_empty() {
            self.reasoning.push_str(&think);
            evs.push(StreamEvent::Reasoning(think));
        }
        if !out.is_empty() {
            self.content.push_str(&out);
            evs.push(StreamEvent::Text(out));
        }
    }

    /// Кінець відповіді: помилка сервера → Err; не-SSE JSON (сервер проігнорував `stream`) розбираємо як звичайну відповідь.
    pub fn finish_body(&mut self) -> Result<Vec<StreamEvent>, String> {
        let mut evs = Vec::new();
        if self.error.is_none() && !self.saw_data && !self.raw.trim().is_empty() {
            let head: String = self.raw.trim().chars().take(300).collect();
            let v = serde_json::from_str::<serde_json::Value>(self.raw.trim()).map_err(|_| lf!("Unexpected response from the server (not SSE): {head}", "Неочікувана відповідь сервера (не SSE): {head}"))?;
            if v.get("error").is_some_and(|e| !e.is_null()) {
                self.error = Some(error_text(&v));
            } else if let Some(msg) = v.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("message")) {
                // той самий розбір, що й для дельти стріму
                let mut delta = msg.clone();
                if let Some(calls) = delta.get_mut("tool_calls").and_then(|t| t.as_array_mut()) {
                    for (i, c) in calls.iter_mut().enumerate() {
                        if let Some(o) = c.as_object_mut() {
                            o.entry("index").or_insert(serde_json::json!(i));
                        }
                    }
                }
                let mut chunk = serde_json::json!({"choices": [{"delta": delta}]});
                for k in ["usage", "timings"] {
                    if let Some(x) = v.get(k) {
                        chunk[k] = x.clone();
                    }
                }
                evs = self.feed(&format!("data: {chunk}"));
            } else {
                return Err(lf!("Unexpected response from the server: {head}", "Неочікувана відповідь сервера: {head}"));
            }
        }
        if let Some(e) = &self.error {
            return Err(lf!("Server error: {e}", "Помилка сервера: {e}"));
        }
        evs.extend(self.finish());
        Ok(evs)
    }

    pub fn finish(&mut self) -> Vec<StreamEvent> {
        let mut evs = Vec::new();
        let (out, think) = self.split.finish();
        self.push_split(out, think, &mut evs);
        evs
    }

    /// Готові tool-виклики (виклик без id отримує згенерований id — деякі сервери його не шлють).
    /// Згенеровані id унікальні між кроками й сесіями (час + лічильник): GUI зіставляє результати тулів за id по всій історії.
    pub fn tool_calls(&self) -> Vec<ToolCall> {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let tag = format!("{ms:x}{:02x}", SEQ.fetch_add(1, Ordering::Relaxed) & 0xff);
        self.calls
            .iter()
            .enumerate()
            .filter(|(_, (_, name, _))| !name.is_empty())
            .map(|(i, (id, name, args))| ToolCall {
                id: if id.is_empty() { format!("call_{tag}_{i}") } else { id.clone() },
                name: name.clone(),
                arguments: args.clone(),
            })
            .collect()
    }
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        // локальна модель може довго обробляти довгий промпт до першого токена
        .timeout_read(Duration::from_secs(900))
        .timeout_write(Duration::from_secs(60))
        .build()
}

/// Що потік HTTP-запиту передає в `stream_chat`.
enum Wire {
    /// Заголовки відповіді отримано; момент відправки вдалої спроби.
    Sent(Instant),
    Line(String),
    End,
    Fail(String),
}

/// Ставить прапорець при виході з `stream_chat` (будь-яким шляхом) — потік запиту кидає з'єднання.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Найдовша пауза за `Retry-After`, яку ще чекаємо автоматично (с).
const MAX_RETRY_WAIT: u64 = 30;

/// Прибрати секрет (API-ключ) з тексту помилки: помилки йдуть у тости, панель подій і історію чату.
pub fn redact(text: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.len() < 4 {
        return text.to_string();
    }
    text.replace(secret, "***")
}

/// Ключ для заголовка `Authorization`: обрізаний; з пробілами, переносами чи не-ASCII — помилка
/// (інакше ureq повертає «invalid header 'Authorization: Bearer <ключ>'», тобто ключ у тексті помилки).
fn auth_key(key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        Ok(key.to_string())
    } else {
        Err(l!(
            "The API key contains spaces, line breaks or non-ASCII characters — paste it again",
            "API-ключ містить пробіли, переноси рядків або не-ASCII символи — вставте його ще раз"
        )
        .into())
    }
}

/// HTTP-запит і читання SSE в окремому потоці: блокуючі `send_string`/`read_line` (тайм-аут читання 900 с —
/// prefill довгого промпту) не тримають «Стоп», бо `stream_chat` лише опитує канал.
fn spawn_request(
    url: String,
    base: String,
    key: String,
    body: String,
    compat_body: String,
    stop: Arc<AtomicBool>,
) -> Result<mpsc::Receiver<Wire>, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("chat-http".into())
        .spawn(move || {
            let agent = http_agent();
            let mut attempt: u64 = 0;
            let mut use_compat = false;
            let mut retried_400 = false;
            let resp = loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let sent = Instant::now();
                let mut req = agent.post(&url).set("Content-Type", "application/json");
                if !key.is_empty() {
                    req = req.set("Authorization", &format!("Bearer {key}"));
                }
                let payload = if use_compat { &compat_body } else { &body };
                match req.send_string(payload) {
                    Ok(r) => {
                        let _ = tx.send(Wire::Sent(sent));
                        break r;
                    }
                    Err(ureq::Error::Status(code, r)) => {
                        let retry_after = r.header("Retry-After").and_then(|s| s.trim().parse::<u64>().ok());
                        let mut text = String::new();
                        let _ = r.into_reader().take(2000).read_to_string(&mut text);
                        // Retry-After довший за межу: не «ретраїмо» раніше, ніж просив сервер (знову 429), а одразу кажемо, скільки чекати
                        if matches!(code, 429 | 502 | 503 | 504) && attempt < 3 && retry_after.map_or(true, |s| s <= MAX_RETRY_WAIT) {
                            let wait_secs = retry_after.unwrap_or(1u64 << attempt).max(1);
                            let deadline = Instant::now() + Duration::from_secs(wait_secs);
                            while Instant::now() < deadline {
                                if stop.load(Ordering::Relaxed) {
                                    return;
                                }
                                let rem = deadline.saturating_duration_since(Instant::now());
                                std::thread::sleep(rem.min(Duration::from_millis(100)));
                            }
                            attempt += 1;
                            continue;
                        }
                        if code == 400 && !retried_400 {
                            let low = text.to_ascii_lowercase();
                            if ["reasoning_effort", "chat_template_kwargs", "stream_options", "unknown", "unsupported", "unrecognized"]
                                .iter()
                                .any(|kw| low.contains(kw))
                            {
                                use_compat = true;
                                retried_400 = true;
                                continue;
                            }
                        }
                        let mut msg = lf!("HTTP {code} from {}: {}", "HTTP {code} від {}: {}", base, text.trim());
                        if let Some(s) = retry_after.filter(|_| matches!(code, 429 | 502 | 503 | 504)) {
                            msg.push_str(&lf!(" (retry after {s} s)", " (повторити через {s} с)"));
                        }
                        let _ = tx.send(Wire::Fail(redact(&msg, &key)));
                        return;
                    }
                    Err(e) => {
                        attempt += 1;
                        if attempt > 2 {
                            let _ = tx.send(Wire::Fail(redact(&lf!("No connection to {}: {e}", "Немає з'єднання з {}: {e}", base), &key)));
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(800 * attempt));
                    }
                }
            };
            let mut reader = BufReader::new(resp.into_reader());
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        let _ = tx.send(Wire::End);
                        return;
                    }
                    // після «Стоп» виходимо — drop закриває сокет, і сервер припиняє генерацію
                    Ok(_) if stop.load(Ordering::Relaxed) || tx.send(Wire::Line(line)).is_err() => return,
                    Ok(_) => {}
                    Err(e) => {
                        let _ = tx.send(Wire::Fail(lf!("Stream interrupted: {e}", "Обрив стріму: {e}")));
                        return;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

/// Блокуючий стрім-чат через v1/chat/completions.
/// `cancel` перевіряється щонайменше раз на 100 мс (і до заголовків відповіді); повертає частковий результат з `cancelled=true`.
pub fn stream_chat(
    t: &ChatTarget,
    messages: &[Message],
    tools: Option<&[ToolDef]>,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(StreamEvent),
) -> Result<ChatResult, String> {
    let url = format!("{}/chat/completions", t.api.base_url.trim_end_matches('/'));
    let body = serde_json::to_string(&ChatRequest::build(t, messages, tools)).map_err(|e| e.to_string())?;
    let compat_body = serde_json::to_string(&ChatRequest::build_with_compat(t, messages, tools, true)).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let _stop = StopOnDrop(stop.clone());
    let rx = spawn_request(url, t.api.base_url.clone(), auth_key(&t.api.api_key)?, body, compat_body, stop)?;
    let mut sent = Instant::now();
    let mut start = Instant::now();
    let mut first: Option<Instant> = None;
    let mut acc = StreamAccumulator::default();
    let mut cancelled = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let line = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Wire::Sent(at)) => {
                sent = at;
                start = Instant::now();
                continue;
            }
            Ok(Wire::Line(line)) => line,
            Ok(Wire::End) => break,
            Ok(Wire::Fail(e)) => return Err(e),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(l!("Stream interrupted", "Обрив стріму").into()),
        };
        for ev in acc.feed(&line) {
            first.get_or_insert_with(Instant::now);
            on(ev);
        }
        if first.is_none() && !acc.calls.is_empty() {
            first = Some(Instant::now());
        }
    }
    let tail = if cancelled { acc.finish() } else { acc.finish_body()? };
    for ev in tail {
        on(ev);
    }
    let gen = first.map(|f| f.elapsed()).unwrap_or_else(|| start.elapsed());
    let mut tps = acc
        .usage
        .map(|u| u.completion_tokens as f32 / gen.as_secs_f32().max(0.05))
        .unwrap_or(0.0);
    // prefill: час до першого токена; кешований префікс завищує оцінку, тому timings сервера — пріоритетніші
    let mut pp = match (acc.usage, first) {
        (Some(u), Some(f)) if u.prompt_tokens > 0 && f.duration_since(sent).as_millis() >= 50 => u.prompt_tokens as f32 / f.duration_since(sent).as_secs_f32().max(0.01),
        _ => 0.0,
    };
    if let Some((p, g)) = acc.timings {
        if p > 0.0 {
            pp = p;
        }
        if g > 0.0 {
            tps = g;
        }
    }
    Ok(ChatResult {
        calls: if cancelled { Vec::new() } else { acc.tool_calls() },
        content: acc.content.trim().to_string(),
        reasoning: acc.reasoning.trim().to_string(),
        usage: acc.usage,
        tps,
        pp,
        gen_ms: start.elapsed().as_millis() as u64,
        cancelled,
    })
}

/// Список моделей сервера (`GET /models`).
pub fn list_models(api: &ApiSettings) -> Result<Vec<String>, String> {
    let url = format!("{}/models", api.base_url.trim_end_matches('/'));
    let key = auth_key(&api.api_key)?;
    let mut req = ureq::AgentBuilder::new().timeout(Duration::from_secs(6)).build().get(&url);
    if !key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    let v: serde_json::Value = req
        .call()
        .map_err(|e| redact(&format!("{e}"), &key))?
        .into_json()
        .map_err(|e| lf!("invalid response: {e}", "некоректна відповідь: {e}"))?;
    Ok(v.get("data")
        .and_then(|d| d.as_array())
        .map(|arr| arr.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
        .unwrap_or_default())
}

/// MIME за розширенням (тільки типові медіа для моделей).
pub fn image_mime(path: &str) -> Option<&'static str> {
    let p = path.to_ascii_lowercase();
    let ext = p.rsplit('.').next()?;
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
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
mod tests {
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
    fn media_content_serializes_to_parts() {
        let m = Message::user_media("подивись", &["data:image/png;base64,AAA".into()]);
        let v = serde_json::to_value(ApiMessage::from(&m)).unwrap();
        assert_eq!(v["content"][0]["text"], "подивись");
        assert_eq!(v["content"][1]["type"], "image_url");
        let t = Message::user("просто текст");
        assert_eq!(serde_json::to_value(ApiMessage::from(&t)).unwrap()["content"], "просто текст");
        assert_eq!(m.content.without_images().image_count(), 0);
    }

    #[test]
    fn ui_fields_never_reach_the_api() {
        let mut m = Message::assistant("відповідь", None);
        m.reasoning = Some("довгі міркування".into());
        m.ms = 1200;
        m.auto = true;
        let v = serde_json::to_value(ApiMessage::from(&m)).unwrap();
        assert!(v.get("reasoning").is_none());
        assert!(v.get("ms").is_none());
        assert!(v.get("auto").is_none());
        assert!(v.get("tool_calls").is_none());
        // але в збереженій історії вони є
        let saved = serde_json::to_value(&m).unwrap();
        assert_eq!(saved["reasoning"], "довгі міркування");
    }

    #[test]
    fn sse_accumulates_content_tool_calls_and_usage() {
        let mut acc = StreamAccumulator::default();
        assert!(acc.feed(": keep-alive").is_empty());
        let e = acc.feed(r#"data: {"choices":[{"delta":{"content":"привіт "}}]}"#);
        assert_eq!(e, vec![StreamEvent::Text("привіт ".into())]);
        acc.feed(r#"data: {"choices":[{"delta":{"reasoning_content":"хм"}}]}"#);
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{\"cmd\":"}}]}}]}"#);
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#);
        acc.feed(r#"data: {"choices":[],"usage":{"prompt_tokens":120,"completion_tokens":7}}"#);
        acc.feed("data: [DONE]");
        assert_eq!(acc.content, "привіт ");
        assert_eq!(acc.reasoning, "хм");
        let calls = acc.tool_calls();
        assert_eq!(calls[0].arguments, "{\"cmd\":\"ls\"}");
        assert_eq!(acc.usage, Some(Usage { prompt_tokens: 120, completion_tokens: 7 }));
    }

    #[test]
    fn tool_call_without_id_gets_generated_id() {
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"ls","arguments":"{}"}}]}}]}"#);
        let a = acc.tool_calls()[0].id.clone();
        assert!(a.starts_with("call_") && a.ends_with("_0"), "{a}");
        // наступний крок/хід з тим самим тулом не повторює id (GUI зіставляє результати за id по всій історії)
        let mut acc2 = StreamAccumulator::default();
        acc2.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"ls","arguments":"{}"}}]}}]}"#);
        assert_ne!(acc2.tool_calls()[0].id, a);
    }

    #[test]
    fn tool_calls_without_index_are_not_merged() {
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"a","function":{"name":"ls","arguments":"{}"}},{"id":"b","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#);
        // продовження без index і без id дописується до останнього виклику
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"grep","arguments":"{\"q\":"}}]}}]}"#);
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"\"x\"}"}}]}}]}"#);
        let c = acc.tool_calls();
        assert_eq!(c.len(), 3);
        assert_eq!((c[0].name.as_str(), c[0].arguments.as_str()), ("ls", "{}"));
        assert_eq!((c[1].name.as_str(), c[1].arguments.as_str()), ("read", r#"{"path":"a"}"#));
        assert_eq!((c[2].name.as_str(), c[2].arguments.as_str()), ("grep", r#"{"q":"x"}"#));
    }

    #[test]
    fn huge_tool_call_index_is_ignored() {
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1000000000000000000,"function":{"name":"ls","arguments":"{}"}}]}}]}"#);
        assert!(acc.calls.len() <= MAX_CALLS);
        assert!(acc.tool_calls().is_empty());
    }

    #[test]
    fn stream_errors_are_reported() {
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"data: {"choices":[{"delta":{"content":"по"}}]}"#);
        acc.feed(r#"error: {"code":500,"message":"context size exceeded","type":"server_error"}"#);
        assert!(acc.finish_body().unwrap_err().contains("context size exceeded"));
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"data: {"error":{"message":"rate limited","code":429}}"#);
        assert!(acc.finish_body().unwrap_err().contains("rate limited"));
        // звичайний SSE без помилок
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"data: {"choices":[{"delta":{"content":"ок"}}]}"#);
        assert_eq!(acc.finish_body().unwrap(), vec![]);
        assert_eq!(acc.content, "ок");
    }

    #[test]
    fn non_streaming_json_body_is_parsed() {
        let mut acc = StreamAccumulator::default();
        for l in ["{", r#"  "choices": [{"message": {"role": "assistant", "content": "<think>хм</think>Привіт", "#, r#"    "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "ls", "arguments": "{}"}}]}}],"#, r#"  "usage": {"prompt_tokens": 5, "completion_tokens": 2}"#, "}"] {
            assert!(acc.feed(l).is_empty());
        }
        let evs = acc.finish_body().unwrap();
        assert!(evs.contains(&StreamEvent::Text("Привіт".into())), "{evs:?}");
        assert_eq!(acc.reasoning, "хм");
        assert_eq!(acc.tool_calls()[0].id, "c1");
        assert_eq!(acc.usage, Some(Usage { prompt_tokens: 5, completion_tokens: 2 }));
        let mut acc = StreamAccumulator::default();
        acc.feed("<html>502 Bad Gateway</html>");
        assert!(acc.finish_body().unwrap_err().contains("502"));
        let mut acc = StreamAccumulator::default();
        acc.feed(r#"{"error":{"message":"model not loaded"}}"#);
        assert!(acc.finish_body().unwrap_err().contains("model not loaded"));
    }

    /// Мінімальний HTTP-сервер на loopback: читає один запит, чекає `hold`, віддає `resp` (якщо є).
    fn serve_once(resp: Option<String>, hold: Duration) -> String {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            // заголовки + тіло за Content-Length
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(h) = text.find("\r\n\r\n") {
                    let len = text[..h].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                    if buf.len() >= h + 4 + len {
                        break;
                    }
                }
            }
            std::thread::sleep(hold);
            if let Some(r) = resp {
                let _ = s.write_all(r.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    /// Loopback-сервер на кілька з'єднань: на кожне — наступна відповідь зі списку; повертає base і записані запити.
    fn serve_seq(responses: Vec<String>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for r in responses {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len = text[..h].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            break;
                        }
                    }
                }
                seen2.lock().unwrap().push(String::from_utf8_lossy(&buf).to_string());
                let _ = s.write_all(r.as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}/v1"), seen)
    }

    fn status_resp(code: &str, extra_headers: &str, body: &str) -> String {
        format!("HTTP/1.1 {code}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    #[test]
    fn rate_limit_is_retried_once_without_duplicating_output() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
        let (base, seen) = serve_seq(vec![
            status_resp("429 Too Many Requests", "Retry-After: 1\r\n", "slow down"),
            status_resp("200 OK", "Content-Type: text/event-stream\r\n", sse),
        ]);
        let t0 = Instant::now();
        let res = chat_with(base, &AtomicBool::new(false)).unwrap();
        assert_eq!(res.content, "ok");
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert!(t0.elapsed() >= Duration::from_millis(900), "Retry-After honoured: {:?}", t0.elapsed());
    }

    #[test]
    fn long_retry_after_fails_fast_instead_of_retrying_early() {
        let (base, seen) = serve_seq(vec![status_resp("429 Too Many Requests", "Retry-After: 120\r\n", "quota")]);
        let t0 = Instant::now();
        let err = chat_with(base, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("429") && err.contains("quota") && err.contains("120"), "{err}");
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn stop_during_backoff_returns_quickly() {
        let (base, _seen) = serve_seq(vec![status_resp("503 Service Unavailable", "Retry-After: 20\r\n", "busy")]);
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            c.store(true, Ordering::Relaxed);
        });
        let t0 = Instant::now();
        assert!(chat_with(base, &cancel).unwrap().cancelled);
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
    }

    #[test]
    fn api_key_never_appears_in_errors() {
        let secret = "sk-test-SECRET-1234567890";
        // сервер віддзеркалює ключ у тілі помилки
        let (base, seen) = serve_seq(vec![status_resp("401 Unauthorized", "", &format!("Incorrect API key provided: {secret}"))]);
        let api = ApiSettings { base_url: base, api_key: format!(" {secret}\n"), ..Default::default() };
        let t = ChatTarget { api: &api, model: "m", thinking: ThinkingLevel::Low };
        let err = stream_chat(&t, &[Message::user("hi")], None, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(err.contains("401") && !err.contains(secret), "{err}");
        // обрізаний ключ іде лише в Authorization
        assert!(seen.lock().unwrap()[0].contains(&format!("Authorization: Bearer {secret}\r\n")));
        // ключ з переносом усередині: ureq дав би «invalid header 'Authorization: Bearer …'»
        let bad = ApiSettings { base_url: "http://127.0.0.1:1/v1".into(), api_key: "sk-AB\nCD-SECRET".into(), ..Default::default() };
        let t = ChatTarget { api: &bad, model: "m", thinking: ThinkingLevel::Low };
        let err = stream_chat(&t, &[Message::user("hi")], None, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(!err.contains("SECRET") && !err.contains("sk-AB"), "{err}");
        assert!(!list_models(&bad).unwrap_err().contains("SECRET"));
        assert_eq!(redact("x sk-1234 y", "sk-1234"), "x *** y");
        assert_eq!(redact("abc", ""), "abc");
    }

    fn chat_with(base: String, cancel: &AtomicBool) -> Result<ChatResult, String> {
        let api = ApiSettings { base_url: base, ..Default::default() };
        let t = ChatTarget { api: &api, model: "m", thinking: ThinkingLevel::Low };
        stream_chat(&t, &[Message::user("hi")], None, cancel, &mut |_| {})
    }

    #[test]
    fn stop_is_honoured_while_waiting_for_the_server() {
        // сервер «думає» 20 с і нічого не шле (prefill довгого промпту)
        let base = serve_once(None, Duration::from_secs(20));
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c.store(true, Ordering::Relaxed);
        });
        let t0 = Instant::now();
        let res = chat_with(base, &cancel).unwrap();
        assert!(res.cancelled);
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    }

    #[test]
    fn sse_and_plain_json_responses_over_http() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"при\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"віт\"}}]}\n\ndata: [DONE]\n\n";
        let r = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}", sse.len());
        let res = chat_with(serve_once(Some(r), Duration::ZERO), &AtomicBool::new(false)).unwrap();
        assert_eq!(res.content, "привіт");
        assert!(!res.cancelled);
        let json = r#"{"choices":[{"message":{"role":"assistant","content":"готово"}}]}"#;
        let r = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}", json.len());
        assert_eq!(chat_with(serve_once(Some(r), Duration::ZERO), &AtomicBool::new(false)).unwrap().content, "готово");
        let r = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\nConnection: close\r\n\r\nboom".to_string();
        assert!(chat_with(serve_once(Some(r), Duration::ZERO), &AtomicBool::new(false)).unwrap_err().contains("boom"));
    }

    #[test]
    fn think_tags_split_across_chunks() {
        let mut s = ThinkSplit::default();
        let mut out = String::new();
        let mut think = String::new();
        for chunk in ["<thi", "nk>план", " дій</th", "ink>Від", "повідь"] {
            let (o, t) = s.push(chunk);
            out.push_str(&o);
            think.push_str(&t);
        }
        let (o, t) = s.finish();
        out.push_str(&o);
        think.push_str(&t);
        assert_eq!(think, "план дій");
        assert_eq!(out, "Відповідь");
    }

    #[test]
    fn request_has_usage_max_tokens_and_tools() {
        let api = ApiSettings { base_url: "http://x/v1".into(), ..Default::default() };
        let t = ChatTarget { api: &api, model: "m", thinking: ThinkingLevel::Low };
        let defs = vec![ToolDef::new("bash", "run", serde_json::json!({"type":"object"}))];
        let msgs = [Message::user("hi")];
        let v = serde_json::to_value(ChatRequest::build(&t, &msgs, Some(&defs))).unwrap();
        assert_eq!(v["reasoning_effort"], "low");
        assert_eq!(v["tool_choice"], "auto");
        assert_eq!(v["tools"][0]["function"]["name"], "bash");
        assert_eq!(v["stream_options"]["include_usage"], true);
        assert_eq!(v["max_tokens"], api.max_out_tokens);
        assert!(v.get("chat_template_kwargs").is_none());
    }

    #[test]
    fn thinking_none_disables_template_thinking() {
        let api = ApiSettings::default();
        let t = ChatTarget { api: &api, model: "m", thinking: ThinkingLevel::None };
        let msgs = [Message::user("hi")];
        let v = serde_json::to_value(ChatRequest::build(&t, &msgs, None)).unwrap();
        assert!(v.get("reasoning_effort").is_none());
        assert!(v.get("tools").is_none());
        assert_eq!(v["chat_template_kwargs"]["enable_thinking"], false);
    }

    #[test]
    fn image_data_url_from_tmp_file() {
        let p = std::env::temp_dir().join("mk_harness_test_pic.png");
        std::fs::write(&p, b"fakepng").unwrap();
        assert!(image_data_url(p.to_str().unwrap()).unwrap().starts_with("data:image/png;base64,"));
        assert_eq!(image_data_url("x.txt"), None);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn is_local_url_detects_local_and_cloud_urls() {
        for local in [
            "http://localhost:8080/v1",
            "https://localhost/v1",
            "http://127.0.0.1:11434/v1",
            "http://[::1]:8080/v1",
            "[::1]",
            "::1",
            "http://192.168.1.42:8000/v1",
            "http://10.0.0.5:8080/v1",
            "http://172.16.0.1/v1",
            "http://172.31.255.1:8080/v1",
            "http://127.0.0.2:8080/v1",
            "http://0.0.0.0:8080/v1",
            "http://gpu-box.local:8080/v1",
            "http://host.docker.internal:11434/v1",
            "http://[fd12::5]:8080/v1",
        ] {
            assert!(is_local_url(local), "expected local: {local}");
        }
        for cloud in [
            "https://api.openai.com/v1",
            "https://api.anthropic.com/v1",
            "https://openrouter.ai/api/v1",
            "http://172.15.0.1/v1",
            "http://172.32.0.1/v1",
            "http://192.169.1.1/v1",
            "",
            // імена, що лише починаються з «приватних» цифр, — не LAN
            "https://10.example.com/v1",
            "https://192.168.evil.io/v1",
            "https://172.16.example.org/v1",
            "https://localhost.example.com/v1",
        ] {
            assert!(!is_local_url(cloud), "expected cloud: {cloud}");
        }
    }

    #[test]
    fn chat_request_strips_chat_template_kwargs_for_cloud_and_compat_mode() {
        let cloud_api = ApiSettings {
            base_url: "https://api.openai.com/v1".into(),
            ..Default::default()
        };
        let cloud_target = ChatTarget {
            api: &cloud_api,
            model: "gpt-4o",
            thinking: ThinkingLevel::None,
        };
        let msgs = [Message::user("hi")];
        let v = serde_json::to_value(ChatRequest::build(&cloud_target, &msgs, None)).unwrap();
        assert!(v.get("chat_template_kwargs").is_none());
        assert!(v.get("reasoning_effort").is_none());
        assert_eq!(v["stream_options"]["include_usage"], true);

        let local_api = ApiSettings::default();
        let local_target = ChatTarget {
            api: &local_api,
            model: "qwen3",
            thinking: ThinkingLevel::Low,
        };
        let v_compat = serde_json::to_value(ChatRequest::build_with_compat(&local_target, &msgs, None, true)).unwrap();
        assert!(v_compat.get("chat_template_kwargs").is_none());
        assert!(v_compat.get("reasoning_effort").is_none());
        assert!(v_compat.get("stream_options").is_none());
    }
}
