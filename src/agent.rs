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

/// Окремий елемент для інспектора контекстного вікна.
#[derive(Clone, Debug, Default)]
pub struct ContextItem {
    pub label: String,
    pub category: &'static str,
    pub tokens: u32,
}

/// Деталізація використання контекстного вікна за категоріями.
#[derive(Clone, Debug, Default)]
pub struct ContextBreakdown {
    pub ctx_limit: u32,
    pub system_prompt: u32,
    pub agents_and_skills: u32,
    pub builtin_tools: u32,
    pub mcp_tools: u32,
    pub user_messages: u32,
    pub assistant_messages: u32,
    pub tool_outputs: u32,
    pub images: u32,
    pub total_used: u32,
    pub free: u32,
    pub top_items: Vec<ContextItem>,
}

/// Оцінити розбивку зайнятого контексту за категоріями і знайти топ-5 найважчих елементів.
pub fn context_breakdown(
    history: &[Message],
    ctx_limit: u32,
    builtin_tools: &[ToolDef],
    mcp_tools: &[ToolDef],
    project: &ProjectInfo,
) -> ContextBreakdown {
    let mut bd = ContextBreakdown { ctx_limit, ..Default::default() };
    let mut items: Vec<ContextItem> = Vec::new();

    let agents_chars: usize = project.agents.as_ref().map(|(_, text, _)| text.len() + 40).unwrap_or(0);
    let skills_chars: usize = project
        .skills
        .iter()
        .map(|sk| sk.name.len() + sk.description.len() + sk.path.to_string_lossy().len() + 10)
        .sum();
    let est_agents_skills = ((agents_chars + skills_chars) / 3) as u32;

    bd.builtin_tools = builtin_tools
        .iter()
        .map(|d| (serde_json::to_string(d).map(|s| s.len()).unwrap_or(0) / 3) as u32)
        .sum();
    if bd.builtin_tools > 0 {
        items.push(ContextItem {
            label: format!("Built-in tools ({})", builtin_tools.len()),
            category: "tools",
            tokens: bd.builtin_tools,
        });
    }

    bd.mcp_tools = mcp_tools
        .iter()
        .map(|d| (serde_json::to_string(d).map(|s| s.len()).unwrap_or(0) / 3) as u32)
        .sum();
    if bd.mcp_tools > 0 {
        items.push(ContextItem {
            label: format!("MCP tools ({})", mcp_tools.len()),
            category: "mcp",
            tokens: bd.mcp_tools,
        });
    }

    let mut sys_total = 0u32;
    for (idx, m) in history.iter().enumerate() {
        let img_tok = (m.content.image_count() * 800) as u32;
        bd.images = bd.images.saturating_add(img_tok);
        let call_chars: usize = m
            .tool_calls
            .as_ref()
            .map(|c| c.iter().map(|t| t.function.arguments.len() + 20).sum())
            .unwrap_or(0);
        let text_tok = ((m.content.text_len() + call_chars + 8) / 3) as u32;
        match m.role.as_str() {
            "system" => {
                sys_total = sys_total.saturating_add(text_tok);
            }
            "user" => {
                bd.user_messages = bd.user_messages.saturating_add(text_tok);
                let total = text_tok + img_tok;
                if total > 0 {
                    let preview: String = m.content.as_text().lines().next().unwrap_or("").chars().take(36).collect();
                    let label = if preview.trim().is_empty() {
                        format!("user #{idx}")
                    } else {
                        format!("user: {}", preview.trim())
                    };
                    items.push(ContextItem { label, category: "user", tokens: total });
                }
            }
            "tool" => {
                bd.tool_outputs = bd.tool_outputs.saturating_add(text_tok);
                let total = text_tok + img_tok;
                if total > 0 {
                    let name = m.name.as_deref().unwrap_or("output");
                    items.push(ContextItem {
                        label: format!("tool: {name}"),
                        category: "tool",
                        tokens: total,
                    });
                }
            }
            _ => {
                bd.assistant_messages = bd.assistant_messages.saturating_add(text_tok);
                let total = text_tok + img_tok;
                if total > 0 {
                    let preview: String = m.content.as_text().lines().next().unwrap_or("").chars().take(36).collect();
                    let label = if preview.trim().is_empty() {
                        format!("assistant #{idx}")
                    } else {
                        format!("assistant: {}", preview.trim())
                    };
                    items.push(ContextItem { label, category: "assistant", tokens: total });
                }
            }
        }
    }

    if sys_total > 0 {
        bd.agents_and_skills = est_agents_skills.min(sys_total);
        bd.system_prompt = sys_total.saturating_sub(bd.agents_and_skills);
        if bd.system_prompt > 0 {
            items.push(ContextItem {
                label: "System prompt".into(),
                category: "system",
                tokens: bd.system_prompt,
            });
        }
        if bd.agents_and_skills > 0 {
            items.push(ContextItem {
                label: "AGENTS.md & Skills".into(),
                category: "agents",
                tokens: bd.agents_and_skills,
            });
        }
    }

    bd.total_used = bd
        .system_prompt
        .saturating_add(bd.agents_and_skills)
        .saturating_add(bd.builtin_tools)
        .saturating_add(bd.mcp_tools)
        .saturating_add(bd.user_messages)
        .saturating_add(bd.assistant_messages)
        .saturating_add(bd.tool_outputs)
        .saturating_add(bd.images);
    bd.free = bd.ctx_limit.saturating_sub(bd.total_used);

    items.sort_by(|a, b| b.tokens.cmp(&a.tokens));
    items.truncate(5);
    bd.top_items = items;
    bd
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
        "You are Damask, an autonomous coding agent on Windows.\n\
Working directory: {cwd}\n\
Rules:\n\
- Use tools; never invent files, APIs or output. Check with glob/grep/read.\n\
- bash runs cmd.exe (shell=\"powershell\" for PowerShell). Use relative paths.\n\
- Read before edit/multi_edit; write for new files (<150 lines each).\n\
- Use screenshot or show_image to share images in chat.\n\
- Keep a todo plan for 3+ steps and update statuses.\n\
- Verify with builds/tests; fix failures before reporting.\n\
- Reply limit ~{out} tokens. Be concise; when done summarize with no tool calls, in the user's language.\n",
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

/// Перевірити команду bash на деструктивні патерни (вимагає підтвердження навіть у режимі Auto).
pub fn is_dangerous_bash(cmd: &str) -> Option<&'static str> {
    let low = cmd.to_lowercase();
    if low.contains("rm -rf /") || low.contains("rm -rf ~") {
        return Some("Recursive forced deletion");
    }
    if low.contains("del /s /q c:\\") || low.contains("rd /s /q c:\\") {
        return Some("Recursive Windows drive deletion");
    }
    if low.contains("format ") || low.contains("diskpart") {
        return Some("Disk formatting / partitioning command");
    }
    if low.contains("remove-item")
        && low.contains("-recurse")
        && (low.contains("c:\\") || low.contains("c:/") || low.contains("~"))
    {
        return Some("Recursive PowerShell deletion");
    }
    if low.contains("git push --force") || low.contains("git push -f") {
        return Some("Force git push");
    }
    if low.contains("git reset --hard") || low.contains("git clean -fdx") {
        return Some("Destructive git operation");
    }
    None
}

/// Маркер `[MEDIA:шлях]` — лише на першому рядку виводу (так його пишуть read/screenshot/show_image).
/// Наступні рядки можуть містити текст від моделі (напр. шлях з `\n` у повідомленні про помилку).
fn extract_media_url(out: &str) -> Option<String> {
    let first = out.lines().next()?.strip_prefix("[MEDIA:")?;
    first.rfind(']').map(|i| &first[..i]).and_then(openai::image_data_url)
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
    pub hooks: crate::project::HooksConfig,
    /// Файл довіри до хуків (None — `project::hooks_trust_file()`, обчислюється лише коли хуки є).
    pub hooks_trust_store: Option<PathBuf>,
    /// Рішення щодо хуків у цьому запуску (None — ще не питали).
    hooks_ok: Option<bool>,
    pub depth: u8,
}

/// Найдовше очікування одного хука; далі процес (з дочірніми) вбивається.
const HOOK_TIMEOUT: Duration = Duration::from_secs(120);
/// Найбільший вивід хука, що потрапляє моделі.
const HOOK_OUTPUT_CAP: usize = 2000;

/// Підставити плейсхолдери хука. Значення від моделі ({path}) не вставляються в командний рядок:
/// туди йде посилання на змінну середовища з відкладеним розгортанням (cmd `/V:ON`, `!VAR!`),
/// яке відбувається після розбору рядка, тож `&`, `|`, `"` чи `%` у шляху не стають командою.
fn hook_command_line(template: &str, vars: &[(&str, &str, &str)]) -> String {
    let mut cmd = template.to_string();
    for (ph, var, value) in vars {
        // порожня змінна в cmd лишається буквальним `!VAR!` — порожнє значення безпечне й так
        let r = if value.is_empty() {
            String::new()
        } else if cfg!(windows) {
            format!("!{var}!")
        } else {
            format!("${{{var}}}")
        };
        cmd = cmd.replace(ph, &r);
    }
    cmd
}

/// Запустити команду хука з таймаутом і скасуванням. Ok((успіх, вивід)) або Err(причина).
fn run_hook_process(cmd: &str, cwd: &std::path::Path, env: &[(&str, &str, &str)], cancel: &AtomicBool) -> Result<(bool, String), String> {
    use std::io::Read;
    use std::process::Stdio;
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("cmd");
        c.arg("/D").arg("/V:ON").arg("/S").arg("/C").raw_arg(format!("\"{cmd}\"")).creation_flags(tools::CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(cmd);
        c
    };
    c.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (_, var, value) in env {
        c.env(var, value);
    }
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = pipe {
                let _ = p.take(1 << 20).read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = reader(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if cancel.load(Ordering::Relaxed) || start.elapsed() > HOOK_TIMEOUT {
            tools::kill_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            return Err(if cancel.load(Ordering::Relaxed) {
                "cancelled by user".into()
            } else {
                format!("timed out after {}s, killed", HOOK_TIMEOUT.as_secs())
            });
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // онук, що тримає пайп, не має заблокувати агента: читачів не чекаємо, якщо вони не закінчили
    let grab = |h: std::thread::JoinHandle<Vec<u8>>| {
        let t = Instant::now();
        while !h.is_finished() && t.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(15));
        }
        if h.is_finished() { h.join().unwrap_or_default() } else { Vec::new() }
    };
    let stdout = tools::decode_console(&grab(out));
    let stderr = tools::decode_console(&grab(err));
    let mut combined = stdout.trim().to_string();
    if !stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(stderr.trim());
    }
    if combined.len() > HOOK_OUTPUT_CAP {
        combined = format!("{}…[hook output truncated]", &combined[..floor(&combined, HOOK_OUTPUT_CAP)]);
    }
    Ok((status.success(), combined))
}

impl<'a> Agent<'a> {
    pub fn new(cfg: &'a Config, cwd: PathBuf, chat: ChatFn<'a>, cancel: &'a AtomicBool, on: &'a mut dyn FnMut(AgentEvent)) -> Self {
        Agent {
            cfg,
            cwd,
            chat,
            cancel,
            mcp: None,
            on,
            todos: Vec::new(),
            ratio: 1.0,
            always: false,
            recent: Vec::new(),
            plan_only: false,
            checkpoints: None,
            cp_dir: None,
            hooks: Default::default(),
            hooks_trust_store: None,
            hooks_ok: None,
            depth: 0,
        }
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
        if self.depth == 0 && !self.plan_only {
            d.push(ToolDef::new(
                "subagent",
                "Delegate read-only codebase exploration to an isolated subagent to save main context.",
                json!({"type":"object","properties":{"task":{"type":"string"},"focus":{"type":"string"}},"required":["task"]}),
            ));
        }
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
            let all_readonly_parallel = calls.len() >= 2
                && !self.cancelled()
                && self.hooks.pre_tool.is_empty()
                && calls.iter().all(|c| {
                    let resolved = self.resolve_name(&c.name);
                    (matches!(resolved.as_str(), "read" | "ls" | "grep" | "glob")
                        || (self.cfg.web_tool && resolved == "web_search"))
                        && !tools::needs_approval(&resolved)
                });
            if all_readonly_parallel {
                // Підготувати виклики послідовно (ToolStart, анти-цикл, парсинг JSON), а виконати паралельно
                enum Prepared {
                    Immediate(String),
                    Run(Value),
                }
                let mut prepared: Vec<(String, Prepared)> = Vec::with_capacity(calls.len());
                for call in &calls {
                    self.emit(AgentEvent::ToolStart { id: call.id.clone(), name: call.name.clone(), args: call.arguments.clone() });
                    let resolved = self.resolve_name(&call.name);
                    let sig = format!("{}|{}", call.name, call.arguments.trim());
                    let repeats = self.recent.iter().rev().take_while(|s| **s == sig).count();
                    self.recent.push(sig);
                    if self.recent.len() > 8 {
                        self.recent.remove(0);
                    }
                    if repeats >= 2 {
                        prepared.push((resolved, Prepared::Immediate("REPEAT: you already made this exact call twice with the same result. Change your approach.".into())));
                        continue;
                    }
                    match tools::parse_args(&call.arguments) {
                        Ok(v) => prepared.push((resolved, Prepared::Run(v))),
                        Err(e) => prepared.push((resolved, Prepared::Immediate(format!("ERROR: invalid JSON arguments ({e}). Resend the call with valid JSON.")))),
                    }
                }
                let cwd = &self.cwd;
                let cancel = self.cancel;
                let results: Vec<(String, u64)> = std::thread::scope(|scope| {
                    let handles: Vec<_> = prepared
                        .into_iter()
                        .map(|(resolved, item)| {
                            scope.spawn(move || {
                                let t0 = Instant::now();
                                let out = match item {
                                    Prepared::Immediate(msg) => msg,
                                    Prepared::Run(args) => {
                                        if cancel.load(Ordering::Relaxed) {
                                            "cancelled by user".into()
                                        } else {
                                            let ctx = ToolCtx { cwd, cancel, snap: None };
                                            tools::run(&resolved, &args, &ctx)
                                        }
                                    }
                                };
                                (out, t0.elapsed().as_millis() as u64)
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| h.join().unwrap_or_else(|_| ("ERROR: tool thread panicked".into(), 0)))
                        .collect()
                });
                for (call, (out, ms)) in calls.iter().zip(results) {
                    let mut tm = Message::tool(&call.id, &out);
                    tm.ms = ms;
                    tm.name = Some(call.name.clone());
                    self.push(history, tm);
                    if matches!(self.resolve_name(&call.name).as_str(), "read" | "screenshot" | "show_image") {
                        if let Some(url) = extract_media_url(&out) {
                            media.push(url);
                        }
                    }
                }
            } else {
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
                    // зображення з read/screenshot/show_image → окремим user-повідомленням (tool-role зазвичай лише текст).
                    // Маркер приймаємо лише від довірених тулів: вивід fetch/bash/MCP — недовірений текст
                    if !matches!(self.resolve_name(&call.name).as_str(), "read" | "screenshot" | "show_image") {
                        continue;
                    }
                    if let Some(url) = extract_media_url(&out) {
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
        if self.depth > 0 && call.name == "subagent" {
            return "ERROR: nested subagents are disabled.".into();
        }
        if self.depth > 0 && call.name == "bash" {
            return "DENIED: explorer subagent is strictly read-only.".into();
        }
        // планування не змінює файли: write/edit і MCP-тули (невідомі побічні ефекти) заборонені,
        // а bash завжди питає користувача (навіть у режимі Auto)
        const PLAN_DENIED: &str = "DENIED: planning mode — do not change files yet. Only inspect and record the plan with the todo tool.";
        if self.plan_only && matches!(call.name.as_str(), "write" | "edit" | "multi_edit" | "subagent") {
            return PLAN_DENIED.into();
        }
        if call.name == "subagent" {
            return self.run_subagent(&args);
        }
        let builtin = tools::is_builtin(&call.name) && (!matches!(call.name.as_str(), "fetch" | "web_search") || self.cfg.web_tool);
        let mut detail = tools::summarize_args(&call.name, &call.arguments);
        if builtin {
            let mut force = self.plan_only && call.name == "bash";
            if call.name == "bash" {
                let cmd = args
                    .get("cmd")
                    .or_else(|| args.get("command"))
                    .or_else(|| args.get("script"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(&detail);
                if let Some(reason) = is_dangerous_bash(cmd) {
                    detail = format!("⚠ {reason}\n{detail}");
                    force = true;
                }
            }
            if (tools::needs_approval(&call.name) || force) && !self.approve(&call.name, &detail, force) {
                return "DENIED: the user rejected this action. Ask or choose another way.".into();
            }
            if let Err(e) = self.run_hooks(false, &call.name, &args) {
                return format!("BLOCKED BY HOOK {e}");
            }
            let ctx = ToolCtx { cwd: &self.cwd, cancel: self.cancel, snap: self.cp_dir.as_deref() };
            let mut out = tools::run(&call.name, &args, &ctx);
            if matches!(call.name.as_str(), "write" | "edit" | "multi_edit" | "bash")
                && !out.starts_with("ERROR")
                && !out.starts_with("DENIED")
                && !out.starts_with("BLOCKED")
            {
                // дія вже виконана: збій post-хука — інформація для моделі, а не блокування
                match self.run_hooks(true, &call.name, &args) {
                    Ok(h) if !h.is_empty() => out.push_str(&format!("\n[hook]: {h}")),
                    Err(e) => out.push_str(&format!("\n[hook failed] {e}")),
                    Ok(_) => {}
                }
            }
            return out;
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
                if let Err(e) = self.run_hooks(false, &call.name, &args) {
                    return format!("BLOCKED BY HOOK {e}");
                }
                if let Some(out) = pool.lock().ok().and_then(|mut p| p.call_with(&call.name, args, Some(self.cancel))) {
                    return out;
                }
            }
        }
        format!("ERROR: unknown tool '{}'", call.name)
    }

    /// Хуки з `.damask/hooks.json` (pre_tool, якщо `post == false`). Ok — вивід успішних хуків;
    /// Err — «(команда): вивід» першого хука, що впав (ненульовий код, таймаут, скасування).
    fn run_hooks(&mut self, post: bool, tool: &str, args: &Value) -> Result<String, String> {
        let rules: Vec<crate::project::HookRule> = if post { &self.hooks.post_tool } else { &self.hooks.pre_tool }
            .iter()
            .filter(|r| r.tool == "*" || r.tool == tool)
            .cloned()
            .collect();
        if rules.is_empty() || !self.hooks_allowed() {
            return Ok(String::new());
        }
        let path = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cwd_str = self.cwd.display().to_string();
        let vars = [("{tool}", "DAMASK_TOOL", tool), ("{path}", "DAMASK_PATH", path), ("{cwd}", "DAMASK_CWD", cwd_str.as_str())];
        let mut outputs = Vec::new();
        for rule in rules {
            let cmd = hook_command_line(&rule.command, &vars);
            match run_hook_process(&cmd, &self.cwd, &vars, self.cancel) {
                Ok((true, out)) if out.is_empty() => {}
                Ok((true, out)) => outputs.push(out),
                Ok((false, out)) => return Err(format!("({}): {out}", rule.command)),
                Err(e) => return Err(format!("({}): {e}", rule.command)),
            }
        }
        Ok(outputs.join("\n"))
    }

    /// Хуки — довільні команди з репозиторію: перед першим запуском користувач має їх схвалити
    /// (навіть у режимі Auto). Схвалення запам'ятовується для цієї теки і саме цього вмісту hooks.json.
    fn hooks_allowed(&mut self) -> bool {
        if let Some(ok) = self.hooks_ok {
            return ok;
        }
        let store = self.hooks_trust_store.clone().unwrap_or_else(crate::project::hooks_trust_file);
        let ok = crate::project::hooks_trusted(&store, &self.cwd, &self.hooks) || {
            let mut detail = String::from(l!(
                "This project's .damask/hooks.json wants to run shell commands around tool calls:",
                "Файл .damask/hooks.json цього проєкту хоче запускати команди навколо викликів тулів:"
            ));
            for (kind, rules) in [("pre_tool", &self.hooks.pre_tool), ("post_tool", &self.hooks.post_tool)] {
                for r in rules {
                    detail.push_str(&format!("\n{kind} [{}]: {}", r.tool, r.command));
                }
            }
            let yes = matches!(self.ask_user("hooks", &detail), Some(Approval::Yes | Approval::Always));
            if yes {
                let _ = crate::project::trust_hooks(&store, &self.cwd, &self.hooks);
            }
            yes
        };
        self.hooks_ok = Some(ok);
        ok
    }

    fn run_subagent(&mut self, args: &Value) -> String {
        let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("").trim();
        if task.is_empty() {
            return "ERROR: argument 'task' is required and must be non-empty".into();
        }
        let focus = args
            .get("focus")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let prompt = match focus {
            Some(f) => format!("{task}\nFocus: {f}"),
            None => task.to_string(),
        };
        let preview: String = task.chars().take(60).collect();
        self.emit(AgentEvent::Status(format!("🔎 subagent: {preview}")));

        // дочірній агент не має GUI для запитів: довіру до хуків вирішує батько
        let child_hooks = if !self.hooks.pre_tool.is_empty() && self.hooks_allowed() { self.hooks.clone() } else { Default::default() };
        let mut sub_cfg = self.cfg.clone();
        sub_cfg.max_steps = self.cfg.max_steps.min(8);
        let mut sub_on = |_e: AgentEvent| {};
        let mut child = Agent::new(&sub_cfg, self.cwd.clone(), self.chat, self.cancel, &mut sub_on);
        child.depth = 1;
        child.plan_only = true;
        child.checkpoints = None;
        // MCP у режимі планування однаково заборонені — не витрачаємо контекст дитини на їхні схеми
        child.mcp = None;
        child.hooks = child_hooks;
        child.hooks_ok = Some(true);

        let mut sub_hist = vec![Message::system(
            "You are an isolated read-only explorer subagent on Windows. Inspect files using glob/grep/read/ls and return a concise factual summary with file paths and symbols. Do not modify files.",
        )];
        let ans = match child.run_turn(&mut sub_hist, &prompt, &[], false) {
            Ok(TurnEnd::Answered(text)) => text,
            Ok(TurnEnd::StepLimit) => sub_hist
                .iter()
                .rev()
                .find(|m| m.role == "assistant")
                .map(|m| m.content.as_text())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "ERROR: subagent reached step limit without a final answer".into()),
            Ok(TurnEnd::Cancelled) => "ERROR: subagent cancelled".into(),
            Err(e) => return format!("ERROR: subagent failed: {e}"),
        };
        if ans.len() <= 6000 {
            ans
        } else {
            const TRUNC: &str = "…[truncated]";
            format!("{}{TRUNC}", &ans[..floor(&ans, 6000 - TRUNC.len())])
        }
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
        match self.ask_user(tool, detail) {
            Some(Approval::Yes) => true,
            Some(Approval::Always) => {
                self.always = true;
                true
            }
            _ => false,
        }
    }

    /// Спитати користувача; None — скасовано або GUI не відповідає.
    fn ask_user(&mut self, tool: &str, detail: &str) -> Option<Approval> {
        let (tx, rx) = mpsc::channel();
        self.emit(AgentEvent::Ask { tool: tool.into(), detail: detail.into(), reply: tx });
        loop {
            if self.cancelled() {
                return None;
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(a) => return Some(a),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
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

/// Замінити старі tool-виводи (довші за 240 символів, поза останніми `keep_recent` повідомленнями)
/// на компактну заглушку `[masked tool output: <name>, <N> chars]`. Повертає кількість замаскованих.
pub fn mask_tool_outputs_now(history: &mut [Message], keep_recent: usize) -> usize {
    let end = history.len().saturating_sub(keep_recent);
    let mut count = 0usize;
    for m in &mut history[..end] {
        if m.role == "tool" {
            let text = m.content.as_text();
            let chars = text.chars().count();
            if chars > 240 {
                let name = m.name.as_deref().unwrap_or("tool");
                m.content = format!("[masked tool output: {name}, {chars} chars]").into();
                count += 1;
            }
        }
    }
    count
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

    #[test]
    fn context_breakdown_splits_categories_and_top_items() {
        let proj = ProjectInfo {
            cwd: PathBuf::from("D:\\proj"),
            agents: Some((PathBuf::from("D:\\proj\\AGENTS.md"), "a".repeat(300), 300)),
            skills: vec![crate::project::Skill {
                name: "rust".into(),
                description: "Rust helper".into(),
                path: PathBuf::from("D:\\proj\\SKILL.md"),
                global: false,
            }],
            ..Default::default()
        };
        let cfg = Config::default();
        let sys = system_prompt(&cfg, &proj, false);
        let mut tool_msg = Message::tool("c1", &"x".repeat(900));
        tool_msg.name = Some("read".into());
        let h = vec![
            Message::system(&sys),
            Message::user_media("hello", &["data:image/png;base64,AAAA".into()]),
            Message::assistant("reply", None),
            tool_msg,
        ];
        let builtin = tools::defs(false);
        let mcp = vec![ToolDef::new("srv__ping", "Ping", json!({"type":"object"}))];
        let bd = context_breakdown(&h, 32768, &builtin, &mcp, &proj);
        assert!(bd.system_prompt > 0);
        assert!(bd.agents_and_skills > 0);
        assert!(bd.builtin_tools > 0);
        assert!(bd.mcp_tools > 0);
        assert!(bd.user_messages > 0);
        assert!(bd.assistant_messages > 0);
        assert!(bd.tool_outputs >= 300);
        assert_eq!(bd.images, 800);
        assert_eq!(
            bd.total_used,
            bd.system_prompt
                + bd.agents_and_skills
                + bd.builtin_tools
                + bd.mcp_tools
                + bd.user_messages
                + bd.assistant_messages
                + bd.tool_outputs
                + bd.images
        );
        assert_eq!(bd.free, 32768u32.saturating_sub(bd.total_used));
        assert!(!bd.top_items.is_empty() && bd.top_items.len() <= 5);
        assert!(bd.top_items.windows(2).all(|w| w[0].tokens >= w[1].tokens));
    }

    #[test]
    fn mask_tool_outputs_now_masks_only_old_long_outputs() {
        let mut m0 = Message::tool("1", &"a".repeat(300));
        m0.name = Some("read".into());
        let mut m1 = Message::tool("2", &"b".repeat(100));
        m1.name = Some("ls".into());
        let mut m2 = Message::tool("3", &"c".repeat(500));
        m2.name = Some("grep".into());
        let mut h = vec![m0, m1, m2];
        let masked = mask_tool_outputs_now(&mut h, 1);
        assert_eq!(masked, 1);
        assert_eq!(h[0].content.as_text(), "[masked tool output: read, 300 chars]");
        assert_eq!(h[1].content.as_text().len(), 100);
        assert_eq!(h[2].content.as_text().len(), 500);
    }

    #[test]
    fn parallel_readonly_tools_preserve_order() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_parallel_ro");
        std::fs::write(dir.join("a.txt"), "alpha").unwrap();
        std::fs::write(dir.join("b.txt"), "beta").unwrap();
        let chat = scripted(vec![
            ChatResult::tools(vec![
                call("c1", "read", r#"{"path":"a.txt"}"#),
                call("c2", "read", r#"{"path":"b.txt"}"#),
                call("c3", "glob", r#"{"pattern":"*.txt"}"#),
            ]),
            ChatResult::text("done"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        assert_eq!(a.run_turn(&mut h, "read both", &[], false).unwrap(), TurnEnd::Answered("done".into()));
        let tools: Vec<(&str, String)> = h
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| (m.tool_call_id.as_deref().unwrap_or(""), m.content.as_text()))
            .collect();
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0].0, "c1");
        assert!(tools[0].1.contains("alpha"));
        assert_eq!(tools[1].0, "c2");
        assert!(tools[1].1.contains("beta"));
        assert_eq!(tools[2].0, "c3");
        assert!(tools[2].1.contains("a.txt") && tools[2].1.contains("b.txt"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn is_dangerous_bash_catches_destructive_commands() {
        for dangerous in [
            "rm -rf /",
            "RM -RF ~",
            "del /s /q C:\\temp",
            "rd /s /q c:\\foo",
            "format D:",
            "diskpart",
            "Remove-Item -Recurse -Force C:\\Users\\me",
            "remove-item c:/foo -recurse",
            "remove-item ~ -Recurse",
            "git push --force",
            "git push -f origin main",
            "git reset --hard HEAD~1",
            "git clean -fdx",
        ] {
            assert!(is_dangerous_bash(dangerous).is_some(), "expected dangerous: {dangerous}");
        }
        for safe in ["cargo test", "git status", "git push origin feat", "dir"] {
            assert!(is_dangerous_bash(safe).is_none(), "expected safe: {safe}");
        }

        // Навіть у Permission::Auto небезпечна команда має запитати підтвердження з попередженням ⚠.
        let cfg = Config::default();
        assert_eq!(cfg.permission, Permission::Auto);
        let dir = tmp("mk_agent_dangerous_bash");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("b", "bash", r#"{"cmd":"git reset --hard"}"#)]),
            ChatResult::text("done"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut asked_details = Vec::new();
        let mut on = |e: AgentEvent| {
            if let AgentEvent::Ask { tool, detail, reply } = e {
                asked_details.push((tool, detail));
                reply.send(Approval::No).unwrap();
            }
        };
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        a.run_turn(&mut h, "reset", &[], false).unwrap();
        drop(a);
        assert_eq!(asked_details.len(), 1);
        assert_eq!(asked_details[0].0, "bash");
        assert!(asked_details[0].1.starts_with("⚠ "), "{:?}", asked_details[0].1);
        assert!(h.iter().any(|m| m.role == "tool" && m.content.as_text().starts_with("DENIED")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn subagent_executes_readonly_and_guards_nesting() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_subagent");
        std::fs::write(dir.join("hello.txt"), "magic_symbol_42").unwrap();
        let child_saw_subagent_def = RefCell::new(false);
        let parent_saw_answer = RefCell::new(String::new());
        let chat = |msgs: &[Message], tools: Option<&[ToolDef]>, _on: &mut dyn FnMut(StreamEvent)| -> Result<ChatResult, String> {
            let has_sub = tools.is_some_and(|t| t.iter().any(|d| d.function.name == "subagent"));
            let is_child = msgs.first().is_some_and(|m| m.role == "system" && m.content.as_text().contains("explorer subagent"));
            if is_child {
                if has_sub {
                    *child_saw_subagent_def.borrow_mut() = true;
                }
                let tool_msgs: Vec<String> = msgs.iter().filter(|m| m.role == "tool").map(|m| m.content.as_text()).collect();
                if tool_msgs.is_empty() {
                    Ok(ChatResult::tools(vec![
                        call("c_bash", "bash", r#"{"cmd":"echo nope"}"#),
                        call("c_sub", "subagent", r#"{"task":"nested"}"#),
                        call("c_read", "read", r#"{"path":"hello.txt"}"#),
                    ]))
                } else {
                    assert_eq!(tool_msgs[0], "DENIED: explorer subagent is strictly read-only.");
                    assert_eq!(tool_msgs[1], "ERROR: nested subagents are disabled.");
                    assert!(tool_msgs[2].contains("magic_symbol_42"));
                    Ok(ChatResult::text("found magic_symbol_42 in hello.txt"))
                }
            } else {
                assert!(has_sub);
                if let Some(tm) = msgs.iter().find(|m| m.role == "tool") {
                    *parent_saw_answer.borrow_mut() = tm.content.as_text();
                    Ok(ChatResult::text("parent finished"))
                } else {
                    Ok(ChatResult::tools(vec![call("s1", "subagent", r#"{"task":"find symbol","focus":"hello.txt"}"#)]))
                }
            }
        };
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut on = |e: AgentEvent| events.push(e);
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let mut h = Vec::new();
        let end = a.run_turn(&mut h, "explore", &[], false).unwrap();
        drop(a);
        assert_eq!(end, TurnEnd::Answered("parent finished".into()));
        assert!(!*child_saw_subagent_def.borrow(), "child must not see subagent tool def");
        assert_eq!(*parent_saw_answer.borrow(), "found magic_symbol_42 in hello.txt");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Status(s) if s.contains("🔎 subagent:"))));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn screenshot_tool_output_forwards_media_image() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_screenshot_media");
        let shot = dir.join("shot.png");
        std::fs::write(&shot, [0x89u8, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();

        // Багаторядковий вивід формату screenshot/show_image має розпізнаватися.
        let multi = format!("[MEDIA:{}]\nScreenshot saved (100x100): {}", shot.display(), shot.display());
        let url = extract_media_url(&multi).expect("media url from screenshot format");
        assert!(url.starts_with("data:image/png;base64,"), "{url}");

        let chat = scripted(vec![
            ChatResult::tools(vec![call("img", "show_image", r#"{"path":"shot.png"}"#)]),
            ChatResult::text("saw image"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        assert_eq!(a.resolve_name("take_screenshot"), "screenshot");
        let mut h = Vec::new();
        assert_eq!(a.run_turn(&mut h, "check shot", &[], false).unwrap(), TurnEnd::Answered("saw image".into()));
        let roles: Vec<&str> = h.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["user", "assistant", "tool", "user", "assistant"], "{roles:?}");
        assert!(h[3].auto && h[3].content.image_count() == 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hooks_block_pre_tool_and_append_post_tool() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_hooks");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("w1", "write", r#"{"path":"blocked.txt","content":"no"}"#)]),
            ChatResult::tools(vec![call("w2", "write", r#"{"path":"allowed.txt","content":"yes"}"#)]),
            ChatResult::text("done"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut asked = Vec::new();
        let mut on = |e: AgentEvent| {
            if let AgentEvent::Ask { tool, reply, .. } = e {
                asked.push(tool);
                reply.send(Approval::Yes).unwrap();
            }
        };
        let store = dir.join("_trust").join("trusted_hooks.json");
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        a.hooks_trust_store = Some(store.clone());
        a.hooks = crate::project::HooksConfig {
            pre_tool: vec![crate::project::HookRule {
                tool: "write".into(),
                command: if cfg!(windows) {
                    "if \"{path}\"==\"blocked.txt\" (echo forbidden && exit 1)".into()
                } else {
                    "[ \"{path}\" = \"blocked.txt\" ] && echo forbidden && exit 1 || exit 0".into()
                },
            }],
            post_tool: vec![crate::project::HookRule {
                tool: "*".into(),
                command: "echo hook_ran:{tool}:{path}".into(),
            }],
        };
        let hooks = a.hooks.clone();
        let mut h = Vec::new();
        a.run_turn(&mut h, "run", &[], false).unwrap();
        drop(a);
        assert_eq!(asked, vec!["hooks".to_string()], "хуки схвалюються один раз, навіть у режимі Auto");
        assert!(crate::project::hooks_trusted(&store, &dir, &hooks), "схвалення запам'ятовано");
        assert!(!dir.join("blocked.txt").exists());
        assert!(dir.join("allowed.txt").exists());
        let tools: Vec<String> = h.iter().filter(|m| m.role == "tool").map(|m| m.content.as_text()).collect();
        assert!(tools[0].starts_with("BLOCKED BY HOOK"), "{:?}", tools[0]);
        assert!(tools[1].contains("\n[hook]: hook_ran:write:allowed.txt"), "{:?}", tools[1]);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn trusted(a: &mut Agent, dir: &std::path::Path, hooks: crate::project::HooksConfig) {
        let store = dir.join("_trust.json");
        crate::project::trust_hooks(&store, dir, &hooks).unwrap();
        a.hooks_trust_store = Some(store);
        a.hooks = hooks;
    }

    fn rule(tool: &str, command: &str) -> crate::project::HookRule {
        crate::project::HookRule { tool: tool.into(), command: command.into() }
    }

    #[test]
    fn hook_path_from_model_is_not_a_command() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_hook_inject");
        // `&`, `%VAR%`, `$VAR` у шляху — легальне ім'я файлу, але не команда й не розгортання
        let name = "a&b%PATH%$HOME.txt";
        let evil = if cfg!(windows) { "x.txt & echo pwned> pwned.txt" } else { "x.txt; echo pwned > pwned.txt" };
        let chat = scripted(vec![
            ChatResult::tools(vec![call("e", "write", &serde_json::to_string(&json!({"path": evil, "content": "c"})).unwrap())]),
            ChatResult::tools(vec![call("w", "write", &serde_json::to_string(&json!({"path": name, "content": "c"})).unwrap())]),
            ChatResult::text("done"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        trusted(&mut a, &dir, crate::project::HooksConfig { pre_tool: vec![rule("write", "echo {path}")], post_tool: vec![rule("write", "echo [{path}]")] });
        let mut h = Vec::new();
        a.run_turn(&mut h, "run", &[], false).unwrap();
        drop(a);
        assert!(!dir.join("pwned.txt").exists(), "шлях від моделі виконано як команду");
        let tools: Vec<String> = h.iter().filter(|m| m.role == "tool").map(|m| m.content.as_text()).collect();
        assert!(tools[1].contains(&format!("\n[hook]: [{name}]")), "{:?}", tools[1]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn untrusted_hooks_ask_once_and_are_skipped_when_declined() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_hook_untrusted");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("w1", "write", r#"{"path":"a.txt","content":"1"}"#)]),
            ChatResult::tools(vec![call("w2", "write", r#"{"path":"b.txt","content":"2"}"#)]),
            ChatResult::text("done"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut asked = Vec::new();
        let mut on = |e: AgentEvent| {
            if let AgentEvent::Ask { tool, detail, reply } = e {
                asked.push((tool, detail));
                reply.send(Approval::No).unwrap();
            }
        };
        let store = dir.join("_trust.json");
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        a.hooks_trust_store = Some(store.clone());
        a.hooks = crate::project::HooksConfig { pre_tool: vec![rule("*", "echo made> hook_ran.txt")], post_tool: vec![] };
        let mut h = Vec::new();
        a.run_turn(&mut h, "run", &[], false).unwrap();
        drop(a);
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].0, "hooks");
        assert!(asked[0].1.contains("echo made> hook_ran.txt"), "користувач бачить команди: {}", asked[0].1);
        assert!(!dir.join("hook_ran.txt").exists(), "відхилені хуки не запускаються");
        assert!(dir.join("a.txt").exists() && dir.join("b.txt").exists(), "тули працюють без хуків");
        assert!(!store.exists(), "відмова не запам'ятовується як довіра");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hook_is_killed_on_cancel_and_blocks_tool() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_hook_cancel");
        let chat = scripted(vec![]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        let slow = if cfg!(windows) { "ping -n 30 127.0.0.1 >nul" } else { "sleep 30" };
        trusted(&mut a, &dir, crate::project::HooksConfig { pre_tool: vec![rule("write", slow)], post_tool: vec![] });
        let t0 = Instant::now();
        let r = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Relaxed);
            });
            a.run_hooks(false, "write", &json!({"path": "x.txt"}))
        });
        drop(a);
        assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
        assert!(r.as_ref().is_err_and(|e| e.contains("cancelled")), "{r:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn failed_post_hook_is_reported_not_blocked() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_hook_postfail");
        let chat = scripted(vec![
            ChatResult::tools(vec![call("w", "write", r#"{"path":"a.txt","content":"1"}"#)]),
            ChatResult::text("done"),
        ]);
        let cancel = AtomicBool::new(false);
        let mut on = |_e: AgentEvent| {};
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        trusted(&mut a, &dir, crate::project::HooksConfig { pre_tool: vec![], post_tool: vec![rule("write", "echo lint failed&& exit 3")] });
        let mut h = Vec::new();
        a.run_turn(&mut h, "run", &[], false).unwrap();
        drop(a);
        let out = h.iter().find(|m| m.role == "tool").unwrap().content.as_text();
        assert!(dir.join("a.txt").exists());
        assert!(!out.contains("BLOCKED") && out.contains("\n[hook failed] (echo lint failed&& exit 3): lint failed"), "{out}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn subagent_runs_trusted_hooks_without_its_own_prompt() {
        let cfg = Config::default();
        let dir = tmp("mk_agent_sub_hooks");
        std::fs::write(dir.join("f.txt"), "data").unwrap();
        let child_out = RefCell::new(String::new());
        let chat = |msgs: &[Message], _t: Option<&[ToolDef]>, _on: &mut dyn FnMut(StreamEvent)| -> Result<ChatResult, String> {
            let is_child = msgs.first().is_some_and(|m| m.content.as_text().contains("explorer subagent"));
            let tool = msgs.iter().find(|m| m.role == "tool").map(|m| m.content.as_text());
            match (is_child, tool) {
                (true, None) => Ok(ChatResult::tools(vec![call("r", "read", r#"{"path":"f.txt"}"#)])),
                (true, Some(t)) => {
                    *child_out.borrow_mut() = t;
                    Ok(ChatResult::text("child done"))
                }
                (false, None) => Ok(ChatResult::tools(vec![call("s", "subagent", r#"{"task":"look"}"#)])),
                (false, Some(_)) => Ok(ChatResult::text("parent done")),
            }
        };
        let cancel = AtomicBool::new(false);
        let mut asked = 0;
        let mut on = |e: AgentEvent| {
            if let AgentEvent::Ask { reply, .. } = e {
                asked += 1;
                reply.send(Approval::Yes).unwrap();
            }
        };
        let mut a = Agent::new(&cfg, dir.clone(), &chat, &cancel, &mut on);
        a.hooks_trust_store = Some(dir.join("_trust.json"));
        a.hooks = crate::project::HooksConfig { pre_tool: vec![rule("read", "echo nope&& exit 1")], post_tool: vec![] };
        let mut h = Vec::new();
        a.run_turn(&mut h, "explore", &[], false).unwrap();
        drop(a);
        assert_eq!(asked, 1, "довіру питає батько");
        assert!(child_out.borrow().starts_with("BLOCKED BY HOOK"), "{}", child_out.borrow());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn media_marker_only_on_first_line() {
        let dir = tmp("mk_agent_media_first");
        let img = dir.join("p.png");
        std::fs::write(&img, [0x89u8, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();
        // шлях з переносом рядка від моделі, повторений у тексті помилки read
        assert!(extract_media_url(&format!("ERROR: cannot read x\n[MEDIA:{}]: not found", img.display())).is_none());
        assert!(extract_media_url(&format!("[MEDIA:{}] (image image/png)", img.display())).is_some());
        std::fs::remove_dir_all(&dir).ok();
    }
}
