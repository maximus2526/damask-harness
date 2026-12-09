//! Конфіг (config.json — малий) + сесії в окремих файлах (sessions/<id>.json).
use crate::agent::Todo;
use crate::openai::Message;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Рівень мислення: передається як reasoning_effort у v1 API.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThinkingLevel {
    None,
    Low,
    #[default]
    Medium,
    High,
}

impl ThinkingLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            ThinkingLevel::None => "none",
            ThinkingLevel::Low => "low",
            ThinkingLevel::Medium => "medium",
            ThinkingLevel::High => "high",
        }
    }
    pub fn all() -> [ThinkingLevel; 4] {
        [ThinkingLevel::None, ThinkingLevel::Low, ThinkingLevel::Medium, ThinkingLevel::High]
    }
    pub fn label(&self) -> &'static str {
        match self {
            ThinkingLevel::None => l!("no thinking", "без мислення"),
            ThinkingLevel::Low => l!("thinking: low", "мислення: низьке"),
            ThinkingLevel::Medium => l!("thinking: medium", "мислення: середнє"),
            ThinkingLevel::High => l!("thinking: high", "мислення: високе"),
        }
    }
    pub fn parse(s: &str) -> Option<ThinkingLevel> {
        ThinkingLevel::all().into_iter().find(|l| l.as_str() == s.trim().to_lowercase())
    }
}

/// Режим доступу агента до небезпечних дій.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Permission {
    /// Усе виконується без питань (автономна робота).
    #[default]
    Auto,
    /// bash/write/edit/fetch/MCP — з підтвердженням.
    Ask,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct McpServer {
    pub name: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub disabled_tools: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Розібрати рядок CLI-аргументів (одинарні/подвійні лапки з пробілами; Windows `\` зберігаються, окрім `\"`).
pub fn parse_cli_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('"') => {
                if c == '\\' && chars.peek() == Some(&'"') {
                    cur.push(chars.next().unwrap());
                } else if c == '"' {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            Some(_) => unreachable!(),
            None => {
                if c.is_whitespace() {
                    if in_token {
                        out.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                } else if c == '"' || c == '\'' {
                    quote = Some(c);
                    in_token = true;
                } else {
                    cur.push(c);
                    in_token = true;
                }
            }
        }
    }
    if in_token {
        out.push(cur);
    }
    out
}

/// API-підключення.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ApiSettings {
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// Вікно контексту моделі (токени) — для індикатора і компактації.
    #[serde(default = "d_ctx")]
    pub ctx_tokens: u32,
    /// Ліміт токенів виводу одного запиту.
    #[serde(default = "d_out")]
    pub max_out_tokens: u32,
    #[serde(default = "d_temp")]
    pub temperature: f32,
}
fn d_ctx() -> u32 {
    32768
}
fn d_out() -> u32 {
    4096
}
fn d_temp() -> f32 {
    0.2
}

impl Default for ApiSettings {
    fn default() -> Self {
        ApiSettings {
            base_url: "http://127.0.0.1:8080/v1".into(),
            api_key: String::new(),
            ctx_tokens: d_ctx(),
            max_out_tokens: d_out(),
            temperature: d_temp(),
        }
    }
}

/// Тип локального сервера моделей.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackendKind {
    /// Ollama: /api/ps, /api/tags, load/unload через keep_alive.
    Ollama,
    /// llama-swap / llama.cpp / Damask Engine / PolyStrata: /health + /v1/models.
    OpenAi,
    /// Лише десктоп-застосунок (кнопка запуску).
    App,
}

/// Пресет запуску (аргументи для start-скрипта).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Preset {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub ctx: u32,
}

/// Локальний сервер моделей у панелі «Система».
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Backend {
    pub name: String,
    pub kind: BackendKind,
    /// Корінь сервера без /v1, напр. http://127.0.0.1:8080.
    #[serde(default)]
    pub url: String,
    /// Команда старту; `{preset}` замінюється ключем пресета.
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub stop: String,
    /// Старт у видимій консолі (живі логи сервера).
    #[serde(default)]
    pub console: bool,
    #[serde(default)]
    pub presets: Vec<Preset>,
}

impl Backend {
    pub fn api_base(&self) -> String {
        format!("{}/v1", self.url.trim_end_matches('/'))
    }
}

fn p(key: &str, label: &str, ctx: u32) -> Preset {
    Preset { key: key.into(), label: label.into(), ctx }
}

/// Стартові бекенди (підлаштовані під скрипти на робочому столі; шляхи редагуються в налаштуваннях).
pub fn default_backends() -> Vec<Backend> {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\user".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| format!("{home}\\AppData\\Local"));
    let damask = format!("{home}\\OneDrive\\Desktop\\LLMs\\Damask-lean2\\win");
    vec![
        Backend {
            name: "Damask Engine".into(),
            kind: BackendKind::OpenAi,
            url: "http://127.0.0.1:8080".into(),
            start: format!("\"{damask}\\start-damask.cmd\" {{preset}}"),
            stop: format!("\"{damask}\\stop-damask.cmd\""),
            console: true,
            presets: vec![
                p("iq4-32k", l!("Qwen4-35B IQ4 · 32k (fast)", "Qwen4-35B IQ4 · 32k (швидко)"), 32768),
                p("iq4-64k", "Qwen4-35B IQ4 · 64k", 65536),
                p("iq4-128k", "Qwen4-35B IQ4 · 128k (BasinKV)", 131072),
                p("iq4-256k", "Qwen4-35B IQ4 · 256k (BasinKV)", 262144),
                p("iq4-df2", l!("Qwen4-35B IQ4 · 32k + DFlash2 (code)", "Qwen4-35B IQ4 · 32k + DFlash2 (код)"), 32768),
                p("q4-32k", "Qwen4-35B Q4_K_XL · 32k", 32768),
                p("abl-32k", "Qwen4-35B abliterated · 32k", 32768),
                p("abl-64k", "Qwen4-35B abliterated · 64k", 65536),
                p("abl-128k", "Qwen4-35B abliterated · 128k (BasinKV)", 131072),
                p("abl-256k", "Qwen4-35B abliterated · 256k (BasinKV)", 262144),
                p("iq4-32k --vision cpu", l!("IQ4 · 32k + images (CPU, 0 VRAM)", "IQ4 · 32k + картинки (CPU, 0 VRAM)"), 32768),
            ],
        },
        Backend {
            name: "PolyStrata".into(),
            kind: BackendKind::OpenAi,
            url: "http://127.0.0.1:8080".into(),
            start: "\"D:\\PolyStrata\\win\\start-polystrata.cmd\" {preset}".into(),
            stop: "\"D:\\PolyStrata\\win\\stop-polystrata.cmd\"".into(),
            console: true,
            presets: vec![
                p("lfm32", l!("LFM2.5-24B · 32k (fastest)", "LFM2.5-24B · 32k (найшвидше)"), 32768),
                p("lfm64", "LFM2.5-24B · 64k", 65536),
                p("lfm128", "LFM2.5-24B · 128k", 131072),
                p("qwen32", "Qwen3.6-35B · 32k", 32768),
                p("qwen64", "Qwen3.6-35B · 64k", 65536),
                p("qwen128", "Qwen3.6-35B · 128k", 131072),
                p("lfm256", "LFM2.5-24B · 256k", 262144),
                p("qwen256", "Qwen3.6-35B · 256k", 262144),
            ],
        },
        Backend {
            name: "Bonsai (llama-swap)".into(),
            kind: BackendKind::OpenAi,
            url: "http://127.0.0.1:9292".into(),
            start: "\"E:\\Tools\\llama-swap\\start-bonsai-ui.cmd\"".into(),
            stop: "\"E:\\Tools\\llama-swap\\stop-bonsai.cmd\"".into(),
            console: true,
            presets: vec![],
        },
        Backend {
            name: "Ollama".into(),
            kind: BackendKind::Ollama,
            url: "http://127.0.0.1:11434".into(),
            start: format!("\"{local}\\Programs\\Ollama\\ollama app.exe\""),
            stop: String::new(),
            console: false,
            presets: vec![],
        },
        Backend {
            name: "Strata Desktop".into(),
            kind: BackendKind::App,
            url: String::new(),
            start: "\"D:\\Strata\\strata-desktop.exe\"".into(),
            stop: String::new(),
            console: false,
            presets: vec![],
        },
    ]
}

/// Сесія. Історія і план зберігаються в окремому файлі (не в config.json).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Session {
    pub id: u32,
    #[serde(default = "default_session_name")]
    pub name: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub thinking: ThinkingLevel,
    /// Папка проєкту (порожньо — домашня тека).
    #[serde(default)]
    pub cwd: String,
    /// Читається і з v2-конфігу (міграція), але в config.json не пишеться.
    #[serde(default, skip_serializing)]
    pub history: Vec<Message>,
    #[serde(default, skip_serializing)]
    pub todos: Vec<Todo>,
    /// Час останньої активності (unix-секунди) — для груп «Сьогодні / Вчора / …».
    #[serde(default)]
    pub updated: u64,
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Налаштування інтерфейсу.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct UiPrefs {
    /// Масштаб інтерфейсу (1.0 = 100%).
    pub scale: f32,
    /// Шукати й підключати локальний ШІ при старті, якщо поточна адреса не відповідає.
    pub auto_connect: bool,
    /// Показувати CPU/RAM/VRAM у рядку стану.
    pub status_monitor: bool,
    /// Автоматично відкривати панель «План», коли агент складає план.
    pub auto_panel: bool,
    /// Показувати хід міркувань моделі в чаті (згорнуто).
    pub show_thinking: bool,
    /// Показувати швидкість генерації (tok/s) під відповідями.
    #[serde(default = "default_true")]
    pub show_speed: bool,
    /// Interface language: "en" (default) or "uk".
    pub lang: String,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs { scale: 1.0, auto_connect: true, status_monitor: true, auto_panel: true, show_thinking: true, show_speed: true, lang: "en".into() }
    }
}

/// Профіль провайдера (хмарного або локального OpenAI-сумісного API).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProviderProfile {
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "d_ctx")]
    pub ctx_tokens: u32,
    #[serde(default)]
    pub curated_models: Vec<String>,
}

/// Готові пресети провайдерів для швидкого підключення.
pub fn default_provider_presets() -> Vec<ProviderProfile> {
    let mk = |name: &str, base_url: &str, ctx_tokens: u32, model: &str, curated: &[&str]| ProviderProfile {
        name: name.into(),
        base_url: base_url.into(),
        api_key: String::new(),
        model: model.into(),
        ctx_tokens,
        curated_models: curated.iter().map(|s| (*s).to_string()).collect(),
    };
    vec![
        mk(
            "OpenCode Go",
            "https://opencode.ai/zen/go/v1",
            131072,
            "opencode-go/deepseek-v4-pro",
            &[
                "opencode-go/deepseek-v4-pro",
                "opencode-go/deepseek-v4.1-flash",
                "opencode-go/kimi-k3",
                "opencode-go/glm-5.3",
                "opencode-go/claude-haiku-5-5",
                "opencode-go/gemini-4-argon",
            ],
        ),
        mk(
            "OpenRouter",
            "https://openrouter.ai/api/v1",
            131072,
            "",
            &["anthropic/claude-sonnet-4", "openai/gpt-4.1", "google/gemini-2.5-pro", "deepseek/deepseek-r1"],
        ),
        mk("OpenAI", "https://api.openai.com/v1", 128000, "", &["gpt-4.1", "gpt-4.1-mini", "o3-mini"]),
        mk("DeepSeek", "https://api.deepseek.com/v1", 65536, "", &["deepseek-chat", "deepseek-reasoner"]),
        mk(
            "Google Gemini",
            "https://generativelanguage.googleapis.com/v1beta/openai",
            131072,
            "",
            &["gemini-2.5-pro", "gemini-2.5-flash"],
        ),
        mk("Groq", "https://api.groq.com/openai/v1", 131072, "", &["llama-3.3-70b-versatile", "qwen-qwq-32b"]),
        mk("xAI (Grok)", "https://api.x.ai/v1", 131072, "", &["grok-3", "grok-3-mini"]),
        mk("Damask Engine (local)", "http://127.0.0.1:8080/v1", 32768, "", &[]),
        mk("Ollama (local)", "http://127.0.0.1:11434/v1", 32768, "", &[]),
        mk("LM Studio (local)", "http://127.0.0.1:1234/v1", 32768, "", &[]),
    ]
}

fn d_role() -> String {
    "coder".into()
}

/// Воркер мультиагентного оркестратора.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OrchestraWorker {
    pub name: String,
    #[serde(default = "d_role")]
    pub role: String, // "coder" | "researcher" | "verifier" | "reviewer"
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub model: String,
    #[serde(default = "d_ctx")]
    pub ctx_tokens: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Налаштування оркестратора (мультиагентний режим).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct OrchestraConfig {
    pub orchestrator_name: String,
    pub orchestrator_base_url: String,
    pub orchestrator_api_key: String,
    pub orchestrator_model: String,
    pub orchestrator_ctx: u32,
    pub workers: Vec<OrchestraWorker>,
    pub use_worktrees: bool,
    pub auto_verify: bool,
    pub max_retries: u32,
}

impl Default for OrchestraConfig {
    fn default() -> Self {
        OrchestraConfig {
            orchestrator_name: "Damask Engine (local)".into(),
            orchestrator_base_url: "http://127.0.0.1:8080/v1".into(),
            orchestrator_api_key: String::new(),
            orchestrator_model: String::new(),
            orchestrator_ctx: d_ctx(),
            workers: Vec::new(),
            use_worktrees: true,
            auto_verify: true,
            max_retries: 2,
        }
    }
}

impl Session {
    pub fn new(id: u32, name: &str, model: &str) -> Session {
        Session {
            id,
            name: name.into(),
            model: model.into(),
            thinking: ThinkingLevel::Medium,
            cwd: String::new(),
            history: Vec::new(),
            todos: Vec::new(),
            updated: unix_now(),
        }
    }
    pub fn cwd_path(&self) -> PathBuf {
        if self.cwd.trim().is_empty() {
            std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
        } else {
            PathBuf::from(&self.cwd)
        }
    }
    /// Оцінка токенів історії (символи/3 + картинки).
    pub fn approx_tokens(&self) -> u32 {
        crate::agent::estimate_tokens(&self.history)
    }
}

/// Файл сесії.
#[derive(Serialize, Deserialize, Default)]
struct SessionFile {
    #[serde(default)]
    history: Vec<Message>,
    #[serde(default)]
    todos: Vec<Todo>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Config {
    pub api: ApiSettings,
    pub max_steps: u32,
    pub permission: Permission,
    /// Тул `fetch` (веб) — вимкнено за замовчуванням: дорогий для контексту.
    pub web_tool: bool,
    pub mcp_servers: Vec<McpServer>,
    pub backends: Vec<Backend>,
    pub sessions: Vec<Session>,
    pub active: usize,
    pub show_right: bool,
    pub ui: UiPrefs,
    /// Найбільший виданий id сесії.
    #[serde(default)]
    pub last_id: u32,
    #[serde(default)]
    pub providers: Vec<ProviderProfile>,
    #[serde(default)]
    pub orchestra: OrchestraConfig,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            api: ApiSettings::default(),
            max_steps: 40,
            permission: Permission::Auto,
            web_tool: false,
            mcp_servers: Vec::new(),
            backends: default_backends(),
            sessions: vec![Session::new(1, crate::l!("New session", "Нова сесія"), "local-model")],
            active: 0,
            show_right: false,
            ui: UiPrefs::default(),
            last_id: 1,
            providers: Vec::new(),
            orchestra: OrchestraConfig::default(),
        }
    }
}

impl Config {
    pub fn active_session(&self) -> Option<&Session> {
        self.sessions.get(self.active.min(self.sessions.len().saturating_sub(1)))
    }
    pub fn active_session_mut(&mut self) -> Option<&mut Session> {
        let i = self.active.min(self.sessions.len().saturating_sub(1));
        self.sessions.get_mut(i)
    }
    pub fn add_session(&mut self, name: &str, model: &str) -> usize {
        // id ніколи не перевикористовуються (інакше нова сесія успадкує чужі usage/план)
        let id = self.sessions.iter().map(|s| s.id).max().unwrap_or(0).max(self.last_id) + 1;
        self.last_id = id;
        let mut s = Session::new(id, name, model);
        // нова сесія успадковує папку і мислення поточної
        if let Some(cur) = self.active_session() {
            s.cwd = cur.cwd.clone();
            s.thinking = cur.thinking;
        }
        self.sessions.push(s);
        self.sessions.len() - 1
    }
    /// Видалити сесію (остання не видаляється). Повертає id видаленої.
    pub fn remove_session(&mut self, idx: usize) -> Option<u32> {
        if self.sessions.len() > 1 && idx < self.sessions.len() {
            let id = self.sessions.remove(idx).id;
            // активна сесія лишається тією самою, навіть якщо видалили ту, що вище в списку
            if idx < self.active {
                self.active -= 1;
            }
            self.active = self.active.min(self.sessions.len() - 1);
            self.last_id = self.last_id.max(id);
            return Some(id);
        }
        None
    }
}

/// Тека даних: `%DAMASK_HOME%` (або старе `%MK_HARNESS_HOME%`), інакше `%APPDATA%\Damask Harness`.
pub fn data_dir() -> PathBuf {
    for var in ["DAMASK_HOME", "MK_HARNESS_HOME"] {
        if let Some(h) = std::env::var_os(var).filter(|h| !h.is_empty()) {
            return PathBuf::from(h);
        }
    }
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| migrate_legacy_dir(&std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))))
        .clone()
}

/// Префікс м'ютекса «одна копія» поточних збірок.
pub const INSTANCE_PREFIX: &str = "Damask-Harness";

/// Перейменування бренду: переносимо `MK-Harness` → `Damask Harness` один раз — і лише коли
/// старою текою ніхто не користується: ні стара збірка, ні Damask, якому раніше не вдалося перейменувати.
fn migrate_legacy_dir(base: &std::path::Path) -> PathBuf {
    let new = base.join("Damask Harness");
    let old = base.join("MK-Harness");
    if !new.exists() && old.is_dir() {
        if legacy_instance_running(&old) || instance_running(INSTANCE_PREFIX, &old) || fs::rename(&old, &new).is_err() {
            return old;
        }
    }
    new
}

/// Ім'я м'ютекса «одна копія» для теки даних (старі збірки — префікс MK-Harness).
pub fn instance_mutex_name(prefix: &str, dir: &std::path::Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    dir.to_string_lossy().to_lowercase().hash(&mut h);
    format!("Local\\{prefix}-{:x}", h.finish())
}

/// Чи працює стара збірка MK-Harness з цією текою даних.
pub fn legacy_instance_running(old_dir: &std::path::Path) -> bool {
    instance_running("MK-Harness", old_dir)
}

/// Чи тримає хтось м'ютекс «одна копія» з цим префіксом для теки даних.
pub fn instance_running(prefix: &str, dir: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> *mut std::ffi::c_void;
            fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
        }
        let name: Vec<u16> = instance_mutex_name(prefix, dir).encode_utf16().chain([0]).collect();
        let h = unsafe { OpenMutexW(0x0010_0000, 0, name.as_ptr()) };
        if h.is_null() {
            return false;
        }
        unsafe { CloseHandle(h) };
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (prefix, dir);
        false
    }
}

/// Блокнот і PowerShell 5 пишуть UTF-8 з BOM — serde його не приймає.
pub fn strip_bom(t: &str) -> &str {
    t.strip_prefix('\u{feff}').unwrap_or(t)
}

fn default_session_name() -> String {
    l!("Session", "Сесія").into()
}

/// Зберегти копію пошкодженого файлу поруч (config.json → config.json.bak-<час>), щоб не втратити дані.
fn backup_corrupt(path: &std::path::Path) -> Option<PathBuf> {
    let name = format!("{}.bak-{}", path.file_name()?.to_string_lossy(), unix_now());
    let bak = path.with_file_name(name);
    fs::copy(path, &bak).ok().map(|_| bak)
}

/// Прочитати текстовий файл: `Ok(None)` — файлу нема. Решта помилок (не UTF-8, файл зайнятий антивірусом
/// чи синхронізацією) — `Err`: їх не можна плутати з «файлу нема», бо перше збереження затре дані.
/// Тимчасову зайнятість пробуємо переждати.
fn read_text(path: &std::path::Path) -> std::io::Result<Option<String>> {
    let mut tries = 0;
    loop {
        match fs::read_to_string(path) {
            Ok(t) => return Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData || tries >= 2 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
    }
}

static LOAD_WARNINGS:std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Попередження, що виникли під час завантаження (показуються в UI один раз).
pub fn take_load_warnings() -> Vec<String> {
    LOAD_WARNINGS.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default()
}

fn warn(msg: String) {
    if let Ok(mut w) = LOAD_WARNINGS.lock() {
        w.push(msg);
    }
}

fn session_path(id: u32) -> PathBuf {
    data_dir().join("sessions").join(format!("{id}.json"))
}

/// Атомарний запис: tmp + rename (не лишає битий файл при падінні).
fn write_atomic(path: &PathBuf, data: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data.as_bytes())?;
        // fsync: після збою живлення не лишиться порожній файл
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Сирий JSON: підтримує v1 (base_url/model у корені), v2 (api/sessions з історією) і v3.
#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    api: Option<ApiSettings>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    thinking: Option<ThinkingLevel>,
    #[serde(default)]
    max_steps: Option<u32>,
    #[serde(default)]
    permission: Option<Permission>,
    #[serde(default)]
    web_tool: bool,
    #[serde(default)]
    mcp_servers: Vec<McpServer>,
    #[serde(default)]
    backends: Option<Vec<Backend>>,
    #[serde(default)]
    sessions: Vec<Session>,
    #[serde(default)]
    active: usize,
    #[serde(default)]
    show_right: Option<bool>,
    #[serde(default)]
    ui: Option<UiPrefs>,
    #[serde(default)]
    last_id: u32,
    // нові секції читаємо поблажливо: один битий профіль (ручна правка, інша версія) не має
    // зробити весь config.json «пошкодженим» і скинути ключ, сесії й решту налаштувань
    #[serde(default)]
    providers: Vec<serde_json::Value>,
    #[serde(default)]
    orchestra: Option<serde_json::Value>,
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Config, D::Error> {
        let raw = Raw::deserialize(d)?;
        let mut cfg = Config::default();
        if let Some(api) = raw.api {
            cfg.api = api;
        }
        if let Some(u) = raw.base_url {
            cfg.api.base_url = u;
        }
        if let Some(k) = raw.api_key {
            cfg.api.api_key = k;
        }
        // старий дефолт 20 кроків замалий для автономної роботи
        cfg.max_steps = raw.max_steps.map(|m| if raw.ui.is_none() { m.max(40) } else { m }).unwrap_or(40);
        cfg.permission = raw.permission.unwrap_or_default();
        cfg.web_tool = raw.web_tool;
        cfg.mcp_servers = raw.mcp_servers;
        if let Some(b) = raw.backends {
            cfg.backends = b;
        }
        if raw.sessions.is_empty() {
            let s = &mut cfg.sessions[0];
            s.model = raw.model.unwrap_or_else(|| "local-model".into());
            if let Some(t) = raw.thinking {
                s.thinking = t;
            }
        } else {
            cfg.sessions = raw.sessions;
        }
        // v2 зберігав системний промпт в історії — прибираємо (він будується щоходу)
        for s in &mut cfg.sessions {
            s.history.retain(|m| m.role != "system");
        }
        cfg.active = raw.active.min(cfg.sessions.len().saturating_sub(1));
        cfg.show_right = raw.show_right.unwrap_or(false);
        cfg.ui = raw.ui.unwrap_or_default();
        cfg.last_id = raw.last_id.max(cfg.sessions.iter().map(|s| s.id).max().unwrap_or(0));
        let bad = raw.providers.len();
        cfg.providers = raw.providers.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
        if cfg.providers.len() < bad {
            warn(lf!("{} provider profile(s) in config.json could not be read and were skipped", "{} профіль(і) провайдерів у config.json не вдалося прочитати — пропущено", bad - cfg.providers.len()));
        }
        if let Some(o) = raw.orchestra.filter(|o| !o.is_null()) {
            match serde_json::from_value(o) {
                Ok(o) => cfg.orchestra = o,
                Err(e) => warn(lf!("Orchestra settings in config.json could not be read ({e}); defaults used", "Налаштування оркестратора в config.json не вдалося прочитати ({e}); використано стандартні")),
            }
        }
        cfg.ui.scale = cfg.ui.scale.clamp(0.8, 1.6);
        Ok(cfg)
    }
}

impl Config {
    pub fn load() -> Config {
        let mut cfg = Self::load_file(&data_dir().join("config.json"));
        // мова — до попереджень нижче, щоб вони були мовою інтерфейсу
        crate::i18n::set(crate::i18n::Lang::from_code(&cfg.ui.lang));
        let mut migrated = false;
        for s in &mut cfg.sessions {
            if s.history.is_empty() {
                let sp = session_path(s.id);
                match read_text(&sp) {
                    Ok(Some(t)) => match serde_json::from_str::<SessionFile>(strip_bom(&t)) {
                        Ok(f) => {
                            s.history = f.history;
                            s.todos = f.todos;
                        }
                        Err(e) => {
                            let bak = backup_corrupt(&sp);
                            warn(lf!("Could not read session “{}” ({e}); backup: {}", "Сесію «{}» не вдалося прочитати ({e}); копія: {}", s.name, bak.map(|b| b.display().to_string()).unwrap_or_default()));
                        }
                    },
                    Ok(None) => {}
                    // не UTF-8 чи файл зайнятий: копія, інакше наступне збереження затре історію
                    Err(e) => {
                        let bak = backup_corrupt(&sp);
                        warn(lf!("Could not read session “{}” ({e}); backup: {}", "Сесію «{}» не вдалося прочитати ({e}); копія: {}", s.name, bak.map(|b| b.display().to_string()).unwrap_or_default()));
                    }
                }
            } else {
                migrated = true;
            }
        }
        if migrated {
            for s in &cfg.sessions {
                let _ = save_session(s);
            }
            let _ = cfg.save();
        }
        // ребрендинг: рушій Damask тепер зветься Damask Engine
        for b in cfg.backends.iter_mut().filter(|b| b.name == "Damask") {
            b.name = "Damask Engine".into();
        }
        cfg
    }

    /// Прочитати config.json. Файлу нема — стандартні налаштування; пошкоджений чи нечитабельний
    /// (не UTF-8 після ручного редагування, зайнятий іншим процесом) — копія, попередження і сесії з файлів,
    /// щоб перше збереження не затерло список сесій і не почало id з початку.
    fn load_file(path: &std::path::Path) -> Config {
        let sessions_dir = path.with_file_name("sessions");
        match read_text(path) {
            Ok(None) => Config::default(),
            Err(e) => {
                let bak = backup_corrupt(path);
                warn(lf!(
                    "config.json could not be read ({e}). Backup saved: {}. Default settings loaded.",
                    "config.json не вдалося прочитати ({e}). Копію збережено: {}. Завантажено стандартні налаштування.",
                    bak.map(|b| b.display().to_string()).unwrap_or_else(|| l!("failed", "не вдалося").into())
                ));
                let mut c = Config::default();
                c.recover_sessions_from_files(&sessions_dir);
                c
            }
            Ok(Some(text)) => match serde_json::from_str::<Config>(strip_bom(&text)) {
                Ok(c) => c,
                Err(e) => {
                    // не перезаписуємо мовчки: копія поруч і попередження в UI
                    let bak = backup_corrupt(path);
                    warn(lf!(
                        "config.json is corrupted ({e}). Backup saved: {}. Default settings loaded.",
                        "config.json пошкоджено ({e}). Копію збережено: {}. Завантажено стандартні налаштування.",
                        bak.map(|b| b.display().to_string()).unwrap_or_else(|| l!("failed", "не вдалося").into())
                    ));
                    let mut c = Config::default();
                    // повернути сесії з файлів, щоб історія не зникла зі списку
                    c.recover_sessions_from_files(&sessions_dir);
                    c
                }
            },
        }
    }

    /// Відновити список сесій з файлів sessions/*.json (якщо config.json втрачено).
    fn recover_sessions_from_files(&mut self, dir: &std::path::Path) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        // лише *.json: недописаний `<id>.tmp` від write_atomic дав би дубль id
        let mut ids: Vec<u32> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
            .filter_map(|p| p.file_stem()?.to_str()?.parse().ok())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        let model = self.sessions.first().map(|s| s.model.clone()).unwrap_or_default();
        self.sessions = ids.iter().map(|&id| Session::new(id, &lf!("Restored session {id}", "Відновлена сесія {id}"), &model)).collect();
        self.last_id = *ids.last().unwrap_or(&1);
        self.active = 0;
    }

    /// Зберегти лише налаштування (без історій — це дешево).
    pub fn save(&self) -> std::io::Result<()> {
        write_atomic(&data_dir().join("config.json"), &serde_json::to_string_pretty(self).unwrap())
    }
}

/// Зберегти історію і план сесії (картинки замінюються міткою — файл лишається малим).
pub fn save_session(s: &Session) -> std::io::Result<()> {
    let history: Vec<Message> = s
        .history
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if m.content.image_count() > 0 {
                m.content = m.content.without_images();
            }
            m
        })
        .collect();
    let f = SessionFile { history, todos: s.todos.clone() };
    write_atomic(&session_path(s.id), &serde_json::to_string(&f).unwrap())
}

pub fn delete_session_file(id: u32) {
    let _ = fs::remove_file(session_path(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_keeps_active_session_and_ids_are_not_reused() {
        let mut c = Config::default();
        let a = c.sessions[0].id;
        let b = c.add_session("B", "m");
        let _cidx = c.add_session("C", "m");
        c.active = b;
        let b_id = c.sessions[b].id;
        assert_eq!(c.remove_session(0), Some(a));
        assert_eq!(c.sessions[c.active].id, b_id, "активна сесія не змінилась");
        let last = c.sessions.last().unwrap().id;
        c.remove_session(c.sessions.len() - 1);
        let n = c.add_session("D", "m");
        assert!(c.sessions[n].id > last, "id видаленої сесії не перевикористано");
        // через серіалізацію лічильник зберігається
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.last_id >= c.sessions[n].id);
    }

    #[test]
    fn defaults_are_sane() {
        let c = Config::default();
        assert_eq!(c.sessions.len(), 1);
        assert!(c.api.base_url.ends_with("/v1"));
        assert_eq!(c.permission, Permission::Auto);
        assert!(!c.web_tool);
        assert!(c.backends.iter().any(|b| b.kind == BackendKind::Ollama));
        assert_eq!(c.backends[0].api_base(), "http://127.0.0.1:8080/v1");
    }

    #[test]
    fn legacy_v1_config_migrates() {
        let legacy = r#"{
            "base_url":"http://old:1234/v1","api_key":"k",
            "model":"qwen-local","thinking":"High","max_steps":7,
            "mcp_servers":[{"name":"fs","command":"mcp-fs","args":["."]}]
        }"#;
        let c: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(c.api.base_url, "http://old:1234/v1");
        assert_eq!(c.api.ctx_tokens, 32768);
        assert_eq!(c.max_steps, 40);
        assert_eq!(c.sessions[0].model, "qwen-local");
        assert_eq!(c.sessions[0].thinking, ThinkingLevel::High);
        assert_eq!(c.mcp_servers.len(), 1);
    }

    #[test]
    fn v2_history_in_config_is_read_but_not_written_back() {
        let v2 = r#"{"api":{"base_url":"http://x/v1","api_key":""},"max_steps":20,
            "sessions":[{"id":3,"name":"S","model":"m","thinking":"None",
            "history":[{"role":"system","content":"старий промпт"},{"role":"user","content":"hi"}]}]}"#;
        let c: Config = serde_json::from_str(v2).unwrap();
        assert_eq!(c.sessions[0].history.len(), 1, "системний промпт прибрано");
        let out = serde_json::to_string(&c).unwrap();
        assert!(!out.contains("history"), "історія не пишеться в config.json");
    }

    #[test]
    fn session_add_inherits_cwd_and_remove_keeps_one() {
        let mut c = Config::default();
        c.sessions[0].cwd = "D:\\proj".into();
        let i = c.add_session("Дослідження", "llama3");
        assert_eq!(c.sessions[i].cwd, "D:\\proj");
        c.active = i;
        assert!(c.remove_session(0).is_some());
        assert!(c.remove_session(0).is_none());
        assert_eq!(c.sessions.len(), 1);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("damask-cfg-{tag}-{}-{}", std::process::id(), unix_now()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn unreadable_config_is_backed_up_and_sessions_recovered() {
        let d = temp_dir("utf8");
        let cfg = d.join("config.json");
        // ANSI-правка: «Сесія» в cp1251 — не UTF-8
        fs::write(&cfg, b"{\"sessions\":[{\"id\":7,\"name\":\"\xd1\xe5\xf1\xb3\xff\"}]}").unwrap();
        fs::create_dir_all(d.join("sessions")).unwrap();
        for f in ["3.json", "7.json", "7.tmp", "notes.txt"] {
            fs::write(d.join("sessions").join(f), "{}").unwrap();
        }
        let c = Config::load_file(&cfg);
        let ids: Vec<u32> = c.sessions.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![3, 7], "сесії відновлено з файлів, без дубля від 7.tmp");
        assert_eq!(c.last_id, 7, "нові id не перезапишуть старі сесії");
        let baks = fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("config.json.bak-")).count();
        assert_eq!(baks, 1, "копія нечитабельного config.json");
        // файлу нема — просто стандартні налаштування, без копій
        let fresh = Config::load_file(&d.join("missing").join("config.json"));
        assert_eq!(fresh.sessions.len(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn read_text_distinguishes_missing_from_unreadable() {
        let d = temp_dir("read");
        assert!(read_text(&d.join("none.json")).unwrap().is_none());
        fs::write(d.join("bad.json"), b"\xff\xfe\x00").unwrap();
        assert!(read_text(&d.join("bad.json")).is_err());
        fs::write(d.join("ok.json"), "{}").unwrap();
        assert_eq!(read_text(&d.join("ok.json")).unwrap().as_deref(), Some("{}"));
        let _ = fs::remove_dir_all(&d);
    }

    /// Damask, що працює на старій теці (перейменування колись не вдалося), не дає її перенести.
    #[cfg(windows)]
    #[test]
    fn legacy_dir_is_not_moved_while_damask_uses_it() {
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(attr: *const std::ffi::c_void, owner: i32, name: *const u16) -> *mut std::ffi::c_void;
            fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
        }
        let base = temp_dir("legacy");
        let old = base.join("MK-Harness");
        fs::create_dir_all(&old).unwrap();
        let name: Vec<u16> = instance_mutex_name(INSTANCE_PREFIX, &old).encode_utf16().chain([0]).collect();
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        assert!(!h.is_null());
        assert_eq!(migrate_legacy_dir(&base), old);
        assert!(old.is_dir(), "тека не перейменована, поки копія працює");
        unsafe { CloseHandle(h) };
        assert_eq!(migrate_legacy_dir(&base), base.join("Damask Harness"));
        assert!(!old.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn thinking_parse() {
        assert_eq!(ThinkingLevel::parse("HIGH"), Some(ThinkingLevel::High));
        assert_eq!(ThinkingLevel::parse("x"), None);
    }

    #[test]
    fn parse_cli_args_handles_quotes_spaces_and_windows_paths() {
        assert!(parse_cli_args("   \t\n  ").is_empty());
        assert_eq!(
            parse_cli_args(r#"-y @scope/pkg "C:\Users\Max\My Docs" 'D:\App Files\bin' --msg="hi \"there\"" --empty="""#),
            vec![
                "-y",
                "@scope/pkg",
                r"C:\Users\Max\My Docs",
                r"D:\App Files\bin",
                r#"--msg=hi "there""#,
                "--empty=",
            ]
        );
        assert_eq!(
            parse_cli_args(r"C:\Tools\mcp.exe --dir=C:\Work\src"),
            vec![r"C:\Tools\mcp.exe", r"--dir=C:\Work\src"]
        );
    }

    #[test]
    fn mcp_server_backwards_json_deserializes_with_defaults() {
        let old = r#"{"name":"fs","command":"npx","args":["-y","fs"]}"#;
        let s: McpServer = serde_json::from_str(old).unwrap();
        assert!(s.enabled);
        assert!(s.url.is_empty());
        assert!(s.env.is_empty());
        assert!(s.cwd.is_none());
        assert!(s.headers.is_empty());
        assert!(s.disabled_tools.is_empty());
    }

    #[test]
    fn provider_presets_and_orchestra_defaults() {
        let presets = default_provider_presets();
        assert_eq!(presets.len(), 10);
        let oc = &presets[0];
        assert_eq!(oc.name, "OpenCode Go");
        assert_eq!(oc.base_url, "https://opencode.ai/zen/go/v1");
        assert_eq!(oc.ctx_tokens, 131072);
        assert_eq!(oc.model, "opencode-go/deepseek-v4-pro");
        assert_eq!(oc.curated_models.len(), 6);
        assert!(presets.iter().any(|p| p.name == "OpenRouter" && p.base_url == "https://openrouter.ai/api/v1"));
        assert!(presets.iter().any(|p| p.name == "Ollama (local)" && p.ctx_tokens == 32768));

        let c = Config::default();
        assert!(c.ui.show_speed);
        assert!(c.providers.is_empty());
        assert!(c.orchestra.use_worktrees);
        assert!(c.orchestra.auto_verify);
        assert_eq!(c.orchestra.max_retries, 2);
        assert_eq!(c.orchestra.orchestrator_base_url, "http://127.0.0.1:8080/v1");
        assert!(c.orchestra.workers.is_empty());

        // битий профіль провайдера чи секція оркестратора не скидають решту налаштувань (ключ, сесії)
        let broken = r#"{"api":{"base_url":"https://api.example.com/v1","api_key":"sk-keep"},
            "sessions":[{"id":7,"name":"S","model":"m"}],
            "providers":[{"name":"ok","base_url":"https://a/v1","api_key":"k1"},{"name":"no-url"},{"name":"bad","base_url":"x","ctx_tokens":-5}],
            "orchestra":{"workers":"oops"}}"#;
        let c: Config = serde_json::from_str(broken).unwrap();
        assert_eq!(c.api.api_key, "sk-keep");
        assert_eq!(c.sessions[0].id, 7);
        assert_eq!(c.providers.len(), 1);
        assert_eq!(c.providers[0].api_key, "k1");
        assert_eq!(c.orchestra, OrchestraConfig::default());
        let _ = take_load_warnings();
        let c: Config = serde_json::from_str(r#"{"orchestra":null}"#).unwrap();
        assert_eq!(c.orchestra, OrchestraConfig::default());

        // Backward compatibility: old config without providers/orchestra/show_speed still loads cleanly
        let old = r#"{"ui":{"scale":1.1,"lang":"uk"}}"#;
        let parsed: Config = serde_json::from_str(old).unwrap();
        assert!(parsed.ui.show_speed);
        assert!(parsed.providers.is_empty());
        assert_eq!(parsed.orchestra.max_retries, 2);
    }
}
