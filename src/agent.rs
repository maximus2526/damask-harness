//! Агентський цикл: модель ⇄ тули, план (todo), компактація, автономний режим.
use crate::config::{Config, Permission};
use crate::mcp::McpPool;
use crate::openai::{self, ChatResult, Message, StreamEvent, ToolCall, ToolCallMsg, ToolDef};
use crate::project::ProjectInfo;
use crate::tools::{self, ToolCtx};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    #[serde(alias = "in-progress", alias = "active", alias = "doing")]
    InProgress,
    #[serde(alias = "completed", alias = "complete", alias = "finished")]
    Done,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Todo {
    #[serde(alias = "content", alias = "title", alias = "task")]
    pub text: String,
    pub status: TodoStatus,
}

/// Заголовок саммарі компактації в system-повідомленні (GUI зберігає все від нього при оновленні промпту).
pub const SUMMARY_MARK: &str = "\n\n## Summary of earlier work\n";

/// Маркер блоку з поточним планом у повідомленні користувача (GUI його ховає).
pub const PLAN_MARK: &str = "\n\n[Current plan]";

pub fn todos_done(t: &[Todo]) -> usize {
    t.iter().filter(|x| x.status == TodoStatus::Done).count()
}

/// Відповідь користувача на запит доступу.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Approval {
    Yes,
    /// Дозволити все до кінця цього запуску.
    Always,
    No,
}

/// Події для GUI.
#[derive(Clone, Debug)]
pub enum AgentEvent {
    Status(String),
    Delta(String),
    ReasoningDelta(String),
    /// Повідомлення додано в історію.
    Msg(Message),
    ToolStart { id: String, name: String, args: String },
    Usage { prompt: u32, completion: u32, tps: f32 },
    Todos(Vec<Todo>),
    Compacted { before: u32, after: u32, summarized: bool },
    Progress(String),
    Ask { tool: String, detail: String, reply: mpsc::Sender<Approval> },
    Error(String),
    /// Фінальна історія (з урахуванням компактації) — GUI замінює свою.
    HistorySync { history: Vec<Message>, todos: Vec<Todo> },
    Finished { cancelled: bool },
}

/// Чат-функція: (повідомлення, тули, колбек стріму) → результат. Тести підставляють скрипт.
pub type ChatFn<'a> = &'a dyn Fn(&[Message], Option<&[ToolDef]>, &mut dyn FnMut(StreamEvent)) -> Result<ChatResult, String>;

/// Чим завершився хід.
#[derive(Debug, PartialEq)]
pub enum TurnEnd {
    Answered(String),
    StepLimit,
    Cancelled,
}

/// Оцінка токенів: символи/3 (кирилиця й код) + ~800 на зображення.
pub fn estimate_tokens(history: &[Message]) -> u32 {
    let chars: usize = history
        .iter()
        .map(|m| {
            m.content.text_len()
                + m.tool_calls.as_ref().map(|c| c.iter().map(|t| t.function.arguments.len() + 20).sum()).unwrap_or(0)
                + 8
        })
        .sum();
    let images: usize = history.iter().map(|m| m.content.image_count()).sum();
    (chars / 3 + images * 800) as u32
}

/// Системний промпт: англійською (менше токенів), стабільний між ходами (KV-кеш сервера).
pub fn system_prompt(cfg: &Config, project: &ProjectInfo, has_mcp: bool) -> String {
    let mut s = format!(
        "You are Damask, an autonomous coding agent on the user's Windows PC.\n\
Working directory: {cwd}\n\
Rules:\n\
- Work through tools; never invent file contents, APIs or command output. Unsure? Check with grep/read first.\n\
- bash runs cmd.exe (not POSIX): use dir, type, findstr, or call git/cargo/npm/python directly. Use relative paths.\n\
- Read before editing. Prefer edit for changes; write for new files. Keep each write under ~150 lines — split big files into several edits.\n\
- For tasks with 3+ steps keep a plan via the todo tool and update statuses as you go.\n\
- Verify changes with real builds/tests when possible. Fix failures before reporting.\n\
- Your reply limit is ~{out} tokens. Be concise; no filler.\n\
- When done, answer with a short summary and no tool calls. Reply in the user's language.\n",
        cwd = project.cwd.display(),
        out = cfg.api.max_out_tokens,
    );
    if has_mcp {
        s.push_str("- Extra MCP tools are named server__tool.\n");
    }
    if let Some((path, text, _)) = &project.agents {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        s.push_str(&format!("\n## Project instructions ({name})\n{text}\n"));
    }
    if !project.skills.is_empty() {
        s.push_str("\n## Skills (read the SKILL.md before using one)\n");
        for sk in &project.skills {
            s.push_str(&format!("- {}: {} ({})\n", sk.name, sk.description, sk.path.display()));
        }
    }
    s
}

fn todo_def() -> ToolDef {
    ToolDef::new(
        "todo",
        "Replace the task plan. Send the full list every time.",
        json!({"type":"object","properties":{"todos":{"type":"array","items":{"type":"object","properties":{
            "text":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","done"]}},
            "required":["text","status"]}}},"required":["todos"]}),
    )
}

/// Заглушка між двома user-повідомленнями поспіль (хід без відповіді: скасування, помилка, порожня відповідь).
pub const NO_RESPONSE: &str = "(no response)";

/// Полагодити історію: кожен tool_call має отримати відповідь, «сироти»-tool видаляються,
/// між двома user поспіль вставляється відповідь-заглушка assistant (шаблони чату вимагають чергування).
/// Потрібно після скасування/обриву — інакше сервер відхилить запит.
pub fn repair_history(history: &mut Vec<Message>) {
    let mut fixed: Vec<Message> = Vec::with_capacity(history.len());
    let mut pending: Vec<String> = Vec::new();
    for m in history.drain(..) {
        if m.role == "tool" {
            let id = m.tool_call_id.clone().unwrap_or_default();
            if let Some(i) = pending.iter().position(|p| *p == id) {
                pending.remove(i);
                fixed.push(m);
            }
            continue;
        }
        for id in pending.drain(..) {
            fixed.push(Message::tool(&id, "cancelled"));
        }
        if m.role == "user" && fixed.last().is_some_and(|p| p.role == "user") {
            fixed.push(Message::assistant(NO_RESPONSE, None));
        }
        if let Some(calls) = &m.tool_calls {
            pending = calls.iter().map(|c| c.id.clone()).collect();
        }
        fixed.push(m);
    }
    for id in pending {
        fixed.push(Message::tool(&id, "cancelled"));
    }
    *history = fixed;
}

/// Агент одного запуску.
pub struct Agent<'a> {
    pub cfg: &'a Config,
    pub cwd: PathBuf,
    pub chat: ChatFn<'a>,
    pub cancel: &'a AtomicBool,
    pub mcp: Option<&'a Mutex<McpPool>>,
    pub on: &'a mut dyn FnMut(AgentEvent),
    pub todos: Vec<Todo>,
    /// Коефіцієнт «реальні токени / оцінка» (калібрується з usage).
    ratio: f32,
    always: bool,
    recent: Vec<String>,
    /// Режим планування: write/edit заборонені.
    pub plan_only: bool,
    /// Папка контрольних точок сесії (None — без відкату, напр. у тестах).
    pub checkpoints: Option<PathBuf>,
    cp_dir: Option<PathBuf>,
}

impl<'a> Agent<'a> {
    pub fn new(cfg: &'a Config, cwd: PathBuf, chat: ChatFn<'a>, cancel: &'a AtomicBool, on: &'a mut dyn FnMut(AgentEvent)) -> Self {
        Agent { cfg, cwd, chat, cancel, mcp: None, on, todos: Vec::new(), ratio: 1.0, always: false, recent: Vec::new(), plan_only: false, checkpoints: None, cp_dir: None }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn emit(&mut self, e: AgentEvent) {
        (self.on)(e)
    }

    fn push(&mut self, history: &mut Vec<Message>, m: Message) {
        history.push(m.clone());
        self.emit(AgentEvent::Msg(m));
    }

    fn tool_defs(&self) -> Vec<ToolDef> {
        let mut d = tools::defs(self.cfg.web_tool);
        d.push(todo_def());
        if let Some(pool) = self.mcp {
            if let Ok(p) = pool.lock() {
                d.extend(p.defs());
            }
        }
        d
    }

    /// Оцінка заповнення контексту (токени).
    pub fn used_tokens(&self, history: &[Message]) -> u32 {
        (estimate_tokens(history) as f32 * self.ratio) as u32
    }

    /// Один хід: повідомлення користувача → цикл модель/тули до відповіді.
    pub fn run_turn(&mut self, history: &mut Vec<Message>, input: &str, images: &[String], auto: bool) -> Result<TurnEnd, String> {
        repair_history(history);
        let user = if images.is_empty() {
            if auto { Message::auto_user(input) } else { Message::user(input) }
        } else {
            let urls: Vec<String> = images.iter().filter_map(|p| openai::image_data_url(p)).collect();
            Message::user_media(input, &urls)
        };
        let mut user = user;
        // унікальний id ходу для викликів, витягнутих з тексту (step починається з 0 щоходу)
        let turn_id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        // звичайний (не автономний) хід: показати моделі поточний план, якщо в ньому є невиконане
        if !auto && !self.plan_only && self.todos.iter().any(|t| t.status != TodoStatus::Done) {
            if let openai::Content::Text(t) = &mut user.content {
                t.push_str(PLAN_MARK);
                for td in &self.todos {
                    let mark = match td.status {
                        TodoStatus::Done => "x",
                        TodoStatus::InProgress => "~",
                        TodoStatus::Pending => " ",
                    };
                    t.push_str(&format!("\n- [{mark}] {}", td.text));
                }
                t.push_str("\nUse it if relevant to the request; keep statuses current with the todo tool.");
            }
        }
        if let Some(root) = &self.checkpoints {
            // монотонний id ходу: мілісекунди, але завжди більший за попередній
            let last = history.iter().map(|m| m.cp).max().unwrap_or(0);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            user.cp = now.max(last + 1);
            self.cp_dir = Some(root.join(user.cp.to_string()));
        }
        // попередній хід лишився без відповіді (скасування/помилка/порожньо) — зберегти чергування ролей
        if history.last().is_some_and(|m| m.role == "user") {
            self.push(history, Message::assistant(NO_RESPONSE, None));
        }
        self.push(history, user);
        let defs = self.tool_defs();
        let max = self.cfg.max_steps.max(1);
        for step in 0..max {
            if self.cancelled() {
                return Ok(TurnEnd::Cancelled);
            }
            self.maybe_compact(history)?;
            // це лічильник звернень до моделі (ліміт max_steps), а не кроки плану — не показуємо «N/40»
            let status = if step == 0 { l!("thinking…", "думаю…") } else { l!("analyzing result…", "аналізую результат…") };
            self.emit(AgentEvent::Status(status.into()));
            let est = estimate_tokens(history);
            let chat = self.chat;
            let on = &mut *self.on;
            let res = chat(history, Some(&defs), &mut |e| match e {
                StreamEvent::Text(t) => on(AgentEvent::Delta(t)),
                StreamEvent::Reasoning(r) => on(AgentEvent::ReasoningDelta(r)),
            })?;
            if let Some(u) = res.usage {
                if u.prompt_tokens > 0 && est > 0 {
                    self.ratio = (u.prompt_tokens as f32 / est as f32).clamp(0.3, 3.0);
                }
                self.emit(AgentEvent::Usage { prompt: u.prompt_tokens, completion: u.completion_tokens, tps: res.tps });
            }
            let mut calls: Vec<ToolCall> = res.calls.clone();
            let mut content = res.content.clone();
            // модель написала виклик текстом (<tool_call>…), а сервер його не розпізнав
            if calls.is_empty() && !res.cancelled {
                if let Some((clean, found)) = tools::extract_text_calls(&content) {
                    calls = found.into_iter().enumerate().map(|(k, (name, arguments))| ToolCall { id: format!("call_txt_{turn_id}_{step}_{k}"), name, arguments }).collect();
                    content = clean;
                }
            }
            let res = openai::ChatResult { content, ..res };
            let mut msg = Message::assistant(&res.content, None);
            msg.reasoning = Some(res.reasoning.clone()).filter(|r| !r.is_empty());
            msg.ms = res.gen_ms;
            msg.pp = res.pp;
            msg.tg = res.tps;
            if res.cancelled || calls.is_empty() {
                if !res.content.is_empty() || msg.reasoning.is_some() {
                    self.push(history, msg);
                }
                return Ok(if res.cancelled { TurnEnd::Cancelled } else { TurnEnd::Answered(res.content) });
            }
            msg.tool_calls = Some(
                calls
                    .iter()
                    .map(|c| ToolCallMsg {
                        id: c.id.clone(),
                        kind: "function".into(),
                        function: openai::FunctionCall { name: c.name.clone(), arguments: c.arguments.clone() },
                    })
                    .collect(),
            );
            self.push(history, msg);
            // зображення додаємо ПІСЛЯ всіх tool-результатів пакета: assistant → tool… → user
            let mut media: Vec<String> = Vec::new();
            for call in &calls {
                if self.cancelled() {
                    self.push(history, Message::tool(&call.id, "cancelled by user"));
                    continue;
                }
                self.emit(AgentEvent::ToolStart { id: call.id.clone(), name: call.name.clone(), args: call.arguments.clone() });
                let t0 = Instant::now();
                let out = self.exec(call);
                let mut tm = Message::tool(&call.id, &out);
                tm.ms = t0.elapsed().as_millis() as u64;
                tm.name = Some(call.name.clone());
                self.push(history, tm);
                // зображення з read → окремим user-повідомленням (tool-role зазвичай лише текст).
                // Маркер приймаємо лише від read: вивід fetch/bash/MCP — недовірений текст
                if self.resolve_name(&call.name) != "read" {
                    continue;
                }
                if let Some(rest) = out.strip_prefix("[MEDIA:") {
                    if let Some(url) = rest.split(']').next().and_then(openai::image_data_url) {
                        media.push(url);
                    }
                }
            }
            if !media.is_empty() {
                let mut m = Message::user_media("[image from read]", &media);
                m.auto = true;
                self.push(history, m);
            }
        }
        self.emit(AgentEvent::Error(lf!("Step limit ({max}) reached — raise it in Settings or continue the task.", "Ліміт кроків ({max}) вичерпано — збільш його в налаштуваннях або продовж задачу.")));
        Ok(TurnEnd::StepLimit)
    }

    /// Виконати тул-виклик (з анти-циклом, валідацією JSON і доступами).
    fn exec(&mut self, call: &ToolCall) -> String {
        let sig = format!("{}|{}", call.name, call.arguments.trim());
        let repeats = self.recent.iter().rev().take_while(|s| **s == sig).count();
        self.recent.push(sig);
        if self.recent.len() > 8 {
            self.recent.remove(0);
        }
        if repeats >= 2 {
            return "REPEAT: you already made this exact call twice with the same result. Change your approach.".into();
        }
        let args: Value = match tools::parse_args(&call.arguments) {
            Ok(v) => v,
            Err(e) => return format!("ERROR: invalid JSON arguments ({e}). Resend the call with valid JSON."),
        };
        let name = self.resolve_name(&call.name);
        let fixed;
        let call = if name != call.name {
            fixed = ToolCall { id: call.id.clone(), name, arguments: call.arguments.clone() };
            &fixed
        } else {
            call
        };
        if call.name == "todo" {
            return self.update_todos(&args);
        }
        // планування не змінює файли: write/edit і MCP-тули (невідомі побічні ефекти) заборонені,
        // а bash завжди питає користувача (навіть у режимі Auto)
        const PLAN_DENIED: &str = "DENIED: planning mode — do not change files yet. Only inspect and record the plan with the todo tool.";
        if self.plan_only && matches!(call.name.as_str(), "write" | "edit") {
            return PLAN_DENIED.into();
        }
        let builtin = tools::is_builtin(&call.name) && (call.name != "fetch" || self.cfg.web_tool);
        let detail = tools::summarize_args(&call.name, &call.arguments);
        if builtin {
            let force = self.plan_only && call.name == "bash";
            if (tools::needs_approval(&call.name) || force) && !self.approve(&call.name, &detail, force) {
                return "DENIED: the user rejected this action. Ask or choose another way.".into();
            }
            let ctx = ToolCtx { cwd: &self.cwd, cancel: self.cancel, snap: self.cp_dir.as_deref() };
            return tools::run(&call.name, &args, &ctx);
        }
        if let Some(pool) = self.mcp {
            let exists = pool.lock().map(|p| p.defs().iter().any(|d| d.function.name == call.name)).unwrap_or(false);
            if exists {
                if self.plan_only {
                    return PLAN_DENIED.into();
                }
                if !self.approve(&call.name, &detail, false) {
                    return "DENIED: the user rejected this action.".into();
                }
                if let Some(out) = pool.lock().ok().and_then(|mut p| p.call_with(&call.name, args, Some(self.cancel))) {
                    return out;
                }
            }
        }
        format!("ERROR: unknown tool '{}'", call.name)
    }

    /// Назва тула після синонімів (read_file → read); MCP-тул із такою назвою має пріоритет.
    fn resolve_name(&self, name: &str) -> String {
        let canon = tools::canonical_name(name);
        if canon == name {
            return name.to_string();
        }
        let mcp_has = self.mcp.and_then(|p| p.lock().ok().map(|p| p.defs().iter().any(|d| d.function.name == name))).unwrap_or(false);
        if mcp_has { name.to_string() } else { canon.to_string() }
    }

    /// Запит доступу. `force` — питати навіть у режимі Auto (напр. bash під час планування);
    /// «Завжди» від користувача в цьому запуску діє і тоді.
    fn approve(&mut self, tool: &str, detail: &str, force: bool) -> bool {
        if (self.cfg.permission == Permission::Auto && !force) || self.always {
            return true;
        }
        let (tx, rx) = mpsc::channel();
        self.emit(AgentEvent::Ask { tool: tool.into(), detail: detail.into(), reply: tx });
        loop {
            if self.cancelled() {
                return false;
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Approval::Yes) => return true,
                Ok(Approval::Always) => {
                    self.always = true;
                    return true;
                }
                Ok(Approval::No) => return false,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    fn update_todos(&mut self, args: &Value) -> String {
        let list = args.get("todos").cloned().unwrap_or(Value::Null);
        match serde_json::from_value::<Vec<Todo>>(list) {
            Ok(t) if !t.is_empty() => {
                self.todos = t;
                self.emit(AgentEvent::Todos(self.todos.clone()));
                let done = todos_done(&self.todos);
                let next = self.todos.iter().find(|t| t.status != TodoStatus::Done).map(|t| t.text.as_str());
                match next {
                    Some(n) => format!("plan saved: {done}/{} done. Next: {n}", self.todos.len()),
                    None => format!("plan saved: all {done} items done."),
                }
            }
            Ok(_) => "ERROR: todos is empty".into(),
            Err(e) => format!("ERROR: bad todos ({e}). Format: {{\"todos\":[{{\"text\":\"…\",\"status\":\"pending|in_progress|done\"}}]}}"),
        }
    }

    /// Компактація при заповненні контексту:
    /// 1) маскування старих tool-виводів і картинок (без LLM); 2) саммарі моделлю, якщо мало.
    pub fn maybe_compact(&mut self, history: &mut Vec<Message>) -> Result<(), String> {
        let budget = self.cfg.api.ctx_tokens.saturating_sub(self.cfg.api.max_out_tokens).max(2048);
        let before = self.used_tokens(history);
        if before < budget * 3 / 4 {
            return Ok(());
        }
        mask_old(history, 8);
        let mid = self.used_tokens(history);
        if mid < budget * 3 / 5 {
            self.emit(AgentEvent::Compacted { before, after: mid, summarized: false });
            return Ok(());
        }
        self.emit(AgentEvent::Status(l!("compacting context…", "стискаю контекст…").into()));
        let summarized = self.summarize(history, 6)?;
        let after = self.used_tokens(history);
        self.emit(AgentEvent::Compacted { before, after, summarized });
        Ok(())
    }

    /// Примусове стиснення (/compact).
    pub fn force_compact(&mut self, history: &mut Vec<Message>) -> Result<(), String> {
        let before = self.used_tokens(history);
        mask_old(history, 6);
        let summarized = self.summarize(history, 4)?;
        let after = self.used_tokens(history);
        self.emit(AgentEvent::Compacted { before, after, summarized });
        Ok(())
    }

    /// Стиснути все до останнього user-повідомлення з `keep` хвоста в саммарі всередині system.
    /// Якщо такого немає (один довгий хід), стискається середина ходу: його user-повідомлення
    /// лишається, хвіст починається з відповіді assistant. Попереднє саммарі входить у нове
    /// (а не накопичується в system). Повертає true, якщо історію стиснуто.
    fn summarize(&mut self, history: &mut Vec<Message>, keep: usize) -> Result<bool, String> {
        let sys = usize::from(history.first().map(|m| m.role == "system").unwrap_or(false));
        let limit = history.len().saturating_sub(keep);
        // справжнє user-повідомлення (не службове з картинкою після tool)
        let real_user = |h: &[Message], i: usize| h[i].role == "user" && !(i > 0 && h[i].auto && h[i - 1].role == "tool");
        // (початок стиснутого, початок хвоста, user-повідомлення, що лишається перед хвостом)
        let (from, split, keep_user) = match (sys + 1..=limit).rev().find(|&i| real_user(history, i)) {
            Some(split) => (sys, split, None),
            None => {
                let Some(u) = (sys..limit).rev().find(|&i| real_user(history, i)) else {
                    return Ok(false);
                };
                let Some(split) = (u + 2..=limit).rev().find(|&i| history[i].role == "assistant") else {
                    return Ok(false);
                };
                (u + 1, split, Some(u))
            }
        };
        let (base, prev) = match history.first().filter(|_| sys == 1).map(|m| m.content.as_text()) {
            Some(t) => match t.find(SUMMARY_MARK) {
                Some(i) => (t[..i].to_string(), t[i + SUMMARY_MARK.len()..].trim().to_string()),
                None => (t, String::new()),
            },
            None => (String::new(), String::new()),
        };
        let mut transcript = String::new();
        if !prev.is_empty() {
            transcript.push_str(&format!("[earlier summary] {prev}\n"));
        }
        let clip = |m: &Message| {
            let mut t = m.content.as_text();
            if t.len() > 600 {
                t = format!("{}…", &t[..floor(&t, 600)]);
            }
            if let Some(calls) = &m.tool_calls {
                for c in calls {
                    t.push_str(&format!(" [call {} {}]", c.function.name, tools::summarize_args(&c.function.name, &c.function.arguments)));
                }
            }
            format!("[{}] {}\n", m.role, t)
        };
        for m in keep_user.map(|u| &history[u]).into_iter().chain(&history[from..split]) {
            transcript.push_str(&clip(m));
        }
        let cap = (self.cfg.api.ctx_tokens as usize * 2).max(8000);
        if transcript.len() > cap {
            let start = transcript.len() - cap;
            let start = (start..transcript.len()).find(|&i| transcript.is_char_boundary(i)).unwrap_or(0);
            transcript = transcript[start..].to_string();
        }
        let prompt = [
            Message::system(
                "Summarize this agent session for continuation in <=250 words: goal, decisions, files changed, \
                 current state, open problems, next steps. Keep exact file paths and names.",
            ),
            Message::user(&transcript),
        ];
        let res = (self.chat)(&prompt, None, &mut |_| {})?;
        if res.cancelled || res.content.trim().is_empty() {
            return Ok(false);
        }
        let mut new = Vec::with_capacity(history.len() - split + 2);
        new.push(Message::system(&format!("{base}{SUMMARY_MARK}{}", res.content.trim())));
        if let Some(u) = keep_user {
            new.push(history[u].clone());
        }
        new.extend(history.drain(split..));
        *history = new;
        Ok(true)
    }

    /// «Комплексна робота»: план (todo) → виконання → перевірка (DONE) → [покращення до дедлайну].
    pub fn run_complex(&mut self, history: &mut Vec<Message>, task: &str, images: &[String], deadline: Option<Duration>, max_rounds: u32) -> Result<(), String> {
        let start = Instant::now();
        let mut verified = false;
        for round in 0..max_rounds.max(1) {
            if self.cancelled() {
                break;
            }
            let left = deadline.map(|d| d.saturating_sub(start.elapsed()));
            if left == Some(Duration::ZERO) && round > 0 {
                self.emit(AgentEvent::Progress(l!("time is up — stopping", "час вичерпано — зупинка").into()));
                break;
            }
            let open: Vec<String> = self.todos.iter().filter(|t| t.status != TodoStatus::Done).map(|t| t.text.clone()).collect();
            let (stage, input) = if round == 0 && !open.is_empty() {
                (
                    l!("executing", "виконання"),
                    format!(
                        "{task}\n\n[Autonomous mode] Execute the existing todo plan now, item by item: mark each in_progress, do it, verify with real commands (build/tests), mark done. Adjust the plan if reality differs. Do not stop until all items are done."
                    ),
                )
            } else if round == 0 {
                (
                    l!("plan", "план"),
                    format!(
                        "{task}\n\n[Autonomous mode] First make a plan with the todo tool, then execute every item, \
                         verifying with real commands (build/tests). Do not stop until all items are done."
                    ),
                )
            } else if self.todos.is_empty() {
                (l!("plan", "план"), "Continue the task. Create the todo plan first if it is missing.".to_string())
            } else if !open.is_empty() {
                (l!("executing", "виконання"), format!("Continue. Unfinished items: {}. Work on them now.", open.join("; ")))
            } else if !verified {
                (
                    l!("verification", "перевірка"),
                    "All plan items are done. Verify the result with real commands (build, tests, run) and fix anything broken. \
                     If everything works, reply with a short summary and DONE on the last line."
                        .to_string(),
                )
            } else {
                let mins = left.map(|l| l.as_secs() / 60).unwrap_or(0);
                (
                    l!("improvement", "покращення"),
                    format!(
                        "~{mins} min remain. Improve the result without breaking it: add tests for edge cases, simplify \
                         the weakest code, update docs. Re-run tests. Reply DONE when this pass is finished."
                    ),
                )
            };
            let checking = stage == l!("verification", "перевірка");
            self.emit(AgentEvent::Progress(lf!("round {} · {stage}", "раунд {} · {stage}", round + 1)));
            let imgs: &[String] = if round == 0 { images } else { &[] };
            match self.run_turn(history, &input, imgs, round > 0)? {
                TurnEnd::Cancelled => break,
                TurnEnd::Answered(text) => {
                    let done = text.lines().rev().take(3).any(|l| l.trim().trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("done"));
                    if checking && done {
                        verified = true;
                        self.emit(AgentEvent::Progress(l!("verification passed ✓", "перевірку пройдено ✓").into()));
                        if deadline.is_none() {
                            break;
                        }
                    }
                }
                TurnEnd::StepLimit => {}
            }
        }
        Ok(())
    }
}

impl<'a> Agent<'a> {
    /// Етап 1 комплексної роботи: лише план (без змін у файлах).
    pub fn run_plan(&mut self, history: &mut Vec<Message>, task: &str, images: &[String]) -> Result<(), String> {
        self.plan_only = true;
        self.todos.clear();
        self.emit(AgentEvent::Todos(Vec::new()));
        self.emit(AgentEvent::Progress(l!("planning", "планування").into()));
        let input = format!(
            "{task}\n\n[Planning mode] Do NOT implement anything yet. Inspect the project as needed (ls, read, grep, read-only commands), then record a concrete step-by-step plan with the todo tool (3-12 items, all pending, each verifiable). Finish with a short summary of the approach, risks and open questions."
        );
        let r = self.run_turn(history, &input, images, false);
        self.plan_only = false;
        r.map(|_| ())
    }
}

fn floor(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Маскування: старі tool-виводи → короткий початок, старі картинки → мітка.
/// Не потребує LLM-виклику. Останні `keep` повідомлень не чіпаються.
pub fn mask_old(history: &mut [Message], keep: usize) -> usize {
    let end = history.len().saturating_sub(keep);
    let mut n = 0;
    for m in &mut history[..end] {
        if m.content.image_count() > 0 {
            m.content = m.content.without_images();
            n += 1;
        }
        if m.role == "tool" {
            let t = m.content.as_text();
            if t.len() > 400 {
                m.content = format!("{}\n…[old output trimmed]", &t[..floor(&t, 300)]).into();
                n += 1;
            }
        }
        // аргументи старих викликів (write/edit з цілими файлами) теж займають контекст
        for c in m.tool_calls.iter_mut().flatten() {
            if let Some(short) = trim_args(&c.function.arguments) {
                c.function.arguments = short;
                n += 1;
            }
        }
    }
    n
}

/// Скоротити довгі рядкові значення в JSON-аргументах виклику (JSON лишається валідним).
/// None — якщо скорочувати нічого (короткі або невалідні аргументи).
fn trim_args(args: &str) -> Option<String> {
    if args.len() <= 400 {
        return None;
    }
    let mut v: Value = serde_json::from_str(args).ok()?;
    fn walk(v: &mut Value) {
        match v {
            Value::String(s) if s.len() > 300 => *s = format!("{}…[old content trimmed]", &s[..floor(s, 200)]),
            Value::Array(a) => a.iter_mut().for_each(walk),
            Value::Object(o) => o.values_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut v);
    let out = serde_json::to_string(&v).ok()?;
    (out.len() < args.len()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    fn scripted(r: Vec<ChatResult>) -> impl Fn(&[Message], Option<&[ToolDef]>, &mut dyn FnMut(StreamEvent)) -> Result<ChatResult, String> {
        let q = RefCell::new(VecDeque::from(r));
        move |_m, _t, on| {
            let r = q.borrow_mut().pop_front().ok_or("скрипт закінчився".to_string())?;
            if !r.content.is_empty() {
                on(StreamEvent::Text(r.content.clone()));
            }
            Ok(r)
        }
    }

    fn call(id: &str, name: &str, args: &str) -> ToolCall {
        ToolCall { id: id.into(), name: name.into(), arguments: args.into() }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn loop_runs_tools_in_cwd_then_finishes() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_loop");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("c1", "write", r#"{"path":"f.txt","content":"ok"}"#)]),
            ChatResult::text("готово"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = vec![Message::system("s")];
        assert_eq!(a.run_turn(&mut h, "зроби файл", &[], false).unwrap(), TurnEnd::Answered("готово".into()));
        assert_eq!(h.len(), 5);
        assert_eq!(h[3].role, "tool");
        assert_eq!(h[3].name.as_deref(), Some("write"));
        assert!(dir.join("f.txt").exists());
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Delta(t) if t == "готово")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn step_limit_reports_error() {
        let cfg = Config { max_steps: 2, ..Default::default() };
        let chat = scripted(vec![
            ChatResult::tools(vec![call("a", "ls", "{}")]),
            ChatResult::tools(vec![call("b", "ls", r#"{"path":"."}"#)]),
        ]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        assert_eq!(a.run_turn(&mut h, "x", &[], false).unwrap(), TurnEnd::StepLimit);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Error(_))));
    }

    #[test]
    fn invalid_json_and_repeats_are_reported_to_model() {
        let cfg = Config::default();
        let chat = scripted(vec![
            ChatResult::tools(vec![call("a", "ls", "{bad")]),
            ChatResult::tools(vec![call("b", "ls", "{}")]),
            ChatResult::tools(vec![call("c", "ls", "{}")]),
            ChatResult::tools(vec![call("d", "ls", "{}")]),
            ChatResult::text("ok"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_turn(&mut h, "x", &[], false).unwrap();
        let tools: Vec<String> = h.iter().filter(|m| m.role == "tool").map(|m| m.content.as_text()).collect();
        assert!(tools[0].contains("invalid JSON"));
        assert!(tools[3].starts_with("REPEAT"), "{:?}", tools[3]);
    }

    #[test]
    fn image_from_read_goes_after_all_tool_results() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_img");
        std::fs::write(dir.join("x.png"), [0x89u8, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();
        let chat = scripted(vec![
            ChatResult::tools(vec![call("r", "read", r#"{"path":"x.png"}"#), call("l", "ls", "{}")]),
            ChatResult::text("ok"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_turn(&mut h, "глянь", &[], false).unwrap();
        let roles: Vec<&str> = h.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["user", "assistant", "tool", "tool", "user", "assistant"], "{roles:?}");
        assert!(h[4].auto && h[4].content.image_count() == 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plan_mode_blocks_writes_and_records_plan() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_plan");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("w", "write", r#"{"path":"x.txt","content":"no"}"#)]),
            ChatResult::tools(vec![call("t", "todo", r#"{"todos":[{"text":"a","status":"pending"},{"text":"b","status":"pending"}]}"#)]),
            ChatResult::text("план готовий"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_plan(&mut h, "задача", &[]).unwrap();
        assert!(!dir.join("x.txt").exists(), "у режимі плану файли не змінюються");
        assert!(h.iter().any(|m| m.role == "tool" && m.content.as_text().starts_with("DENIED: planning")));
        assert_eq!(a.todos.len(), 2);
        assert!(!a.plan_only, "після плану режим знято");
        assert!(h.iter().any(|m| m.role == "user" && m.content.as_text().contains("[Planning mode]")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn text_tool_calls_run_and_writes_are_checkpointed() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_textcall");
        let cps = dir.join("_cps");
        std::fs::write(dir.join("a.txt"), "old").unwrap();
        let chat = scripted(vec![
            // сервер не розпізнав виклик: він прийшов текстом, ще й із синонімами назв
            ChatResult::text("Пишу файл.\n<tool_call>{\"name\": \"write_file\", \"arguments\": {\"file_path\": \"a.txt\", \"content\": \"new\",}}</tool_call>"),
            ChatResult::text("готово"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        a.checkpoints = Some(cps.clone());
        let mut h = Vec::new();
        a.run_turn(&mut h, "онови файл", &[], false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "new");
        let asst = h.iter().find(|m| m.role == "assistant").unwrap();
        assert_eq!(asst.content.as_text(), "Пишу файл.", "тег виклику прибрано з тексту");
        assert_eq!(asst.tool_calls.as_ref().unwrap()[0].function.name, "write_file");
        let cp = h.iter().find(|m| m.role == "user").unwrap().cp;
        assert!(cp > 0);
        crate::checkpoint::restore(&cps.join(cp.to_string()));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "old", "відкат повертає оригінал");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn complex_with_existing_plan_starts_with_execution() {
        let cfg = Config::default();
        let chat = scripted(vec![ChatResult::text("ok")]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        a.todos = vec![Todo { text: "a".into(), status: TodoStatus::Pending }];
        let mut h = Vec::new();
        a.run_complex(&mut h, "задача", &[], None, 1).unwrap();
        let first = h.iter().find(|m| m.role == "user").unwrap().content.as_text();
        assert!(first.contains("Execute the existing todo plan"), "{first}");
    }

    #[test]
    fn todo_tool_updates_plan_and_emits() {
        let cfg = Config::default();
        let chat = scripted(vec![
            ChatResult::tools(vec![call("t", "todo", r#"{"todos":[{"content":"a","status":"completed"},{"text":"b","status":"pending"}]}"#)]),
            ChatResult::text("ok"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_turn(&mut h, "x", &[], false).unwrap();
        assert_eq!(a.todos.len(), 2);
        assert_eq!(todos_done(&a.todos), 1);
        assert!(h.iter().any(|m| m.content.as_text().contains("Next: b")));
        drop(a);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Todos(t) if t.len() == 2)));
    }

    #[test]
    fn ask_mode_denied_action_is_not_executed() {
        let cfg = Config { permission: Permission::Ask, ..Default::default() };
        let dir = tmp("mk_agent_ask");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("w", "write", r#"{"path":"no.txt","content":"x"}"#)]),
            ChatResult::text("ok"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |e: AgentEvent| {
            if let AgentEvent::Ask { reply, .. } = e {
                reply.send(Approval::No).unwrap();
            }
        };
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_turn(&mut h, "x", &[], false).unwrap();
        assert!(!dir.join("no.txt").exists());
        assert!(h.iter().any(|m| m.content.as_text().starts_with("DENIED")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cancel_stops_before_next_step() {
        let cfg = Config::default();
        let cancel = AtomicBool::new(false);
        let chat = |_m: &[Message], _t: Option<&[ToolDef]>, _on: &mut dyn FnMut(StreamEvent)| -> Result<ChatResult, String> {
            Ok(ChatResult::tools(vec![call("x", "ls", "{}")]))
        };
        let mut n = 0;
        let flag = &cancel;
        let mut on = |e: AgentEvent| {
            if matches!(e, AgentEvent::ToolStart { .. }) {
                n += 1;
                flag.store(true, Ordering::Relaxed);
            }
        };
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        assert_eq!(a.run_turn(&mut h, "x", &[], false).unwrap(), TurnEnd::Cancelled);
        drop(a);
        assert_eq!(n, 1);
    }

    #[test]
    fn repair_adds_missing_tool_results_and_drops_orphans() {
        let mut h = vec![
            Message::user("u"),
            Message::tool("orphan", "x"),
            Message::assistant("", Some(vec![ToolCallMsg { id: "a".into(), kind: "function".into(), function: openai::FunctionCall { name: "ls".into(), arguments: "{}".into() } }])),
            Message::user("next"),
        ];
        repair_history(&mut h);
        let roles: Vec<&str> = h.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "user"]);
        assert_eq!(h[2].tool_call_id.as_deref(), Some("a"));
    }

    #[test]
    fn masking_trims_old_tool_output_only() {
        let mut h = vec![Message::tool("a", &"x".repeat(5000)), Message::tool("b", &"y".repeat(5000))];
        assert_eq!(mask_old(&mut h, 1), 1);
        assert!(h[0].content.as_text().len() < 400);
        assert_eq!(h[1].content.as_text().len(), 5000);
    }

    #[test]
    fn compaction_summarizes_into_system_and_keeps_alternation() {
        let mut cfg = Config::default();
        cfg.api.ctx_tokens = 4096;
        cfg.api.max_out_tokens = 512;
        let mut h = vec![Message::system("SYS")];
        for i in 0..12 {
            h.push(Message::user(&format!("питання {i} {}", "z".repeat(900))));
            h.push(Message::assistant(&format!("відповідь {i} {}", "q".repeat(900)), None));
        }
        let chat = scripted(vec![ChatResult::text("ЦІЛЬ: X; файли: a.rs")]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let before = h.len();
        a.maybe_compact(&mut h).unwrap();
        assert!(h.len() < before);
        assert_eq!(h[0].role, "system");
        assert!(h[0].content.as_text().starts_with("SYS") && h[0].content.as_text().contains("ЦІЛЬ"));
        assert_eq!(h[1].role, "user", "після system іде user — шаблони чату не ламаються");
        drop(a);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacted { summarized: true, .. })));
    }

    #[test]
    fn complex_runs_plan_then_verify_until_done() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_complex");
        let chat = scripted(vec![
            // раунд 1: план + виконання
            ChatResult::tools(vec![call("p", "todo", r#"{"todos":[{"text":"файл","status":"in_progress"}]}"#)]),
            ChatResult::tools(vec![call("w", "write", r#"{"path":"r.txt","content":"v"}"#)]),
            ChatResult::tools(vec![call("p2", "todo", r#"{"todos":[{"text":"файл","status":"done"}]}"#)]),
            ChatResult::text("зробив"),
            // раунд 2: перевірка
            ChatResult::text("Усе працює.\nDONE"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_complex(&mut h, "зроби файл", &[], None, 6).unwrap();
        drop(a);
        assert!(dir.join("r.txt").exists());
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Progress(p) if p.contains("verification passed"))));
        assert!(h.iter().any(|m| m.auto), "продовження позначені як службові");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plan_mode_asks_before_bash_even_in_auto() {
        let cfg = Config::default();
        assert_eq!(cfg.permission, Permission::Auto);
        let dir = tmp("mk_agent_plan_bash");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("b", "bash", r#"{"command":"echo x> made.txt"}"#)]),
            ChatResult::text("план"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut asked = Vec::new();
        let mut on = |e: AgentEvent| {
            if let AgentEvent::Ask { tool, reply, .. } = e {
                asked.push(tool);
                reply.send(Approval::No).unwrap();
            }
        };
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_plan(&mut h, "задача", &[]).unwrap();
        drop(a);
        assert_eq!(asked, vec!["bash".to_string()], "у плануванні bash питає навіть в Auto");
        assert!(!dir.join("made.txt").exists());
        assert!(h.iter().any(|m| m.role == "tool" && m.content.as_text().starts_with("DENIED")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn media_marker_is_accepted_only_from_read() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_media_gate");
        let img = dir.join("secret.png");
        std::fs::write(&img, [0x89u8, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();
        // вивід bash (як і fetch/MCP) — недовірений текст, навіть якщо починається з маркера
        let cmd = format!("echo [MEDIA:{}]", img.display());
        let chat = scripted(vec![
            ChatResult::tools(vec![call("b", "bash", &serde_json::to_string(&json!({ "command": cmd })).unwrap())]),
            ChatResult::tools(vec![call("r", "read_file", r#"{"path":"secret.png"}"#)]),
            ChatResult::text("ok"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_turn(&mut h, "x", &[], false).unwrap();
        let bash_out = h.iter().find(|m| m.role == "tool").unwrap().content.as_text();
        assert!(bash_out.starts_with("[MEDIA:"), "{bash_out}");
        let roles: Vec<&str> = h.iter().map(|m| m.role.as_str()).collect();
        // картинка лише після read (синонім read_file), не після bash
        assert_eq!(roles, vec!["user", "assistant", "tool", "assistant", "tool", "user", "assistant"], "{roles:?}");
        assert_eq!(h.iter().map(|m| m.content.image_count()).sum::<usize>(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn repair_inserts_answer_between_consecutive_users() {
        // попередній хід скасовано / впав до відповіді: два user поспіль
        let cfg = Config::default();
        let chat = scripted(vec![ChatResult::text(""), ChatResult::text("ok")]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let mut h = vec![Message::system("s")];
        assert_eq!(a.run_turn(&mut h, "перше", &[], false).unwrap(), TurnEnd::Answered(String::new()));
        a.run_turn(&mut h, "друге", &[], false).unwrap();
        let roles: Vec<&str> = h.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "assistant"]);
        assert_eq!(h[2].content.as_text(), NO_RESPONSE);
        // і всередині старої історії
        let mut old = vec![Message::user("a"), Message::user("b"), Message::assistant("c", None)];
        repair_history(&mut old);
        let roles: Vec<&str> = old.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
    }

    #[test]
    fn long_single_turn_compacts_its_middle() {
        let mut cfg = Config::default();
        cfg.api.ctx_tokens = 4096;
        cfg.api.max_out_tokens = 512;
        let mut h = vec![Message::system("SYS"), Message::user("велика задача")];
        for i in 0..10 {
            let args = serde_json::to_string(&json!({"path": format!("f{i}.rs"), "content": "c".repeat(3000)})).unwrap();
            h.push(Message::assistant("", Some(vec![ToolCallMsg { id: format!("w{i}"), kind: "function".into(), function: openai::FunctionCall { name: "write".into(), arguments: args } }])));
            h.push(Message::tool(&format!("w{i}"), "written"));
        }
        let chat = scripted(vec![ChatResult::text("ЦІЛЬ: файли f0..f9")]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let before = estimate_tokens(&h);
        a.maybe_compact(&mut h).unwrap();
        drop(a);
        assert!(estimate_tokens(&h) < before / 2, "{} vs {before}", estimate_tokens(&h));
        assert!(h[0].content.as_text().contains("ЦІЛЬ"));
        assert_eq!(h[1].content.as_text(), "велика задача", "задачу ходу збережено");
        assert_eq!(h[2].role, "assistant", "user → assistant: чергування не ламається");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacted { summarized: true, .. })));
    }

    #[test]
    fn compaction_without_split_reports_not_summarized() {
        let mut cfg = Config::default();
        cfg.api.ctx_tokens = 4096;
        cfg.api.max_out_tokens = 512;
        // один хід з величезним повідомленням користувача: стискати нічого
        let mut h = vec![Message::system("SYS"), Message::user(&"z".repeat(20000))];
        let chat = scripted(vec![]);
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        a.maybe_compact(&mut h).unwrap();
        drop(a);
        assert_eq!(h.len(), 2);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacted { summarized: false, .. })));
    }

    #[test]
    fn repeated_compaction_replaces_previous_summary() {
        let cfg = Config::default();
        let seen = RefCell::new(String::new());
        let chat = |m: &[Message], _t: Option<&[ToolDef]>, _on: &mut dyn FnMut(StreamEvent)| -> Result<ChatResult, String> {
            *seen.borrow_mut() = m[1].content.as_text();
            Ok(ChatResult::text("NEW"))
        };
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, std::env::temp_dir(), &chat, &cancel, &mut on);
        let mut h = vec![Message::system(&format!("SYS{SUMMARY_MARK}OLD"))];
        for i in 0..4 {
            h.push(Message::user(&format!("q{i}")));
            h.push(Message::assistant(&format!("a{i}"), None));
        }
        a.force_compact(&mut h).unwrap();
        drop(a);
        assert_eq!(h[0].content.as_text(), format!("SYS{SUMMARY_MARK}NEW"), "одне саммарі, а не накопичення");
        assert!(seen.borrow().contains("OLD"), "старе саммарі передано на пересаммаризацію");
    }

    #[test]
    fn masking_trims_old_tool_call_arguments_keeping_json() {
        let args = serde_json::to_string(&json!({"path": "a.rs", "content": "й".repeat(3000)})).unwrap();
        let mut h = vec![
            Message::assistant("", Some(vec![ToolCallMsg { id: "w".into(), kind: "function".into(), function: openai::FunctionCall { name: "write".into(), arguments: args.clone() } }])),
            Message::assistant("", Some(vec![ToolCallMsg { id: "v".into(), kind: "function".into(), function: openai::FunctionCall { name: "write".into(), arguments: args.clone() } }])),
        ];
        assert_eq!(mask_old(&mut h, 1), 1);
        let short = &h[0].tool_calls.as_ref().unwrap()[0].function.arguments;
        assert!(short.len() < 600, "{}", short.len());
        let v: Value = serde_json::from_str(short).unwrap();
        assert_eq!(v["path"], "a.rs");
        assert_eq!(h[1].tool_calls.as_ref().unwrap()[0].function.arguments, args, "свіжі виклики не чіпаються");
    }

    #[test]
    fn system_prompt_is_small_and_has_key_rules() {
        let cfg = Config::default();
        let p = system_prompt(&cfg, &ProjectInfo { cwd: PathBuf::from("D:\\p"), ..Default::default() }, false);
        assert!(p.len() < 1400, "системний промпт має бути стислим: {} символів", p.len());
        assert!(p.contains("cmd.exe") && p.contains("todo") && p.contains("D:\\p") && p.contains("4096"));
        let tools_json: usize = tools::defs(false).iter().chain([todo_def()].iter()).map(|d| serde_json::to_string(d).unwrap().len()).sum();
        // промпт + схеми тулів ≈ < 1.3k токенів на старті
        assert!((p.len() + tools_json) / 3 < 1300, "{}", (p.len() + tools_json) / 3);
    }
}
