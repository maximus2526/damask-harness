//! GUI Damask Harness 1.0: сесії, чат, план, події, система (моніторинг + моделі), проєкт.
mod chat;
mod dialogs;
mod markdown;
mod model_manager;
mod orchestra_ui;
mod panels;
mod system;
pub mod theme;

use crate::agent::{self, AgentEvent, Approval, Todo};
use crate::backends::BackendStatus;
use crate::checkpoint;
use crate::config::{self, Config, ThinkingLevel};
use crate::discover::{self, Found};
use crate::mcp::{McpPool, McpStatus};
use crate::openai::{self, Message};
use crate::project::{self, ProjectInfo};
use crate::sysmon::{self, Monitor};
use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EvKind {
    Tool,
    Plan,
    Error,
    Info,
}

pub struct EvItem {
    pub time: String,
    pub kind: EvKind,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Plan,
    Events,
    System,
    Project,
}

pub enum Job {
    Turn { text: String, images: Vec<String> },
    Complex { task: String, images: Vec<String>, minutes: Option<f64>, rounds: u32 },
    /// Етап 1 автономної роботи: лише план.
    Plan { text: String, images: Vec<String> },
    Compact,
}

/// Поточний запуск агента.
pub struct Run {
    rx: mpsc::Receiver<AgentEvent>,
    cancel: Arc<AtomicBool>,
    pub started: Instant,
    pub session_id: u32,
    pub complex: bool,
    /// Етап планування (Job::Plan) — лише після нього тост «План готовий».
    planning: bool,
    pub status: String,
    stop_at: Option<Instant>,
    /// Коли історію сесії востаннє збережено на диск під час роботи.
    saved_at: Instant,
    pub live_text: String,
    pub live_reason: String,
    /// (id, тул, аргументи, старт)
    pub pending: Vec<(String, String, String, Instant)>,
    finished: bool,
    cancelled: bool,
}

/// Стан підключення до моделі.
#[derive(Clone, PartialEq)]
pub enum Conn {
    Checking,
    Online,
    Offline(String),
}

/// Відкладена дія з UI (щоб не конфліктувати з позиченнями під час рендеру).
pub enum Action {
    Send(String),
    SetInput(String),
    Retry,
    EditFrom(usize),
    Rewind(usize),
    Copy(String),
    OpenSettings,
    OpenConnect,
    OpenContext,
    MaskToolOutputs,
    CompactNow,
    ShowMore,
    PickFolder,
    ExecutePlan,
    Stop,
    Unqueue(usize),
    ForkSession,
    OpenDiff(Option<String>),
}

/// Живий стан мультиагентного оркестратора.
pub struct OrchestraRun {
    pub rx: Option<mpsc::Receiver<crate::orchestra::OrchEvent>>,
    pub cancel: Arc<AtomicBool>,
    pub goal: String,
    pub plan: Option<crate::orchestra::OrchPlan>,
    pub states: HashMap<String, (crate::orchestra::OrchTaskStatus, String, String)>,
    pub logs: HashMap<String, Vec<String>>,
    pub status: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub running: bool,
    pub planning: bool,
    pub view_tab: u8, // 0 = Mission & DAG, 1 = Team & Settings
    pub auto_run_after_plan: bool,
    pub expanded_worker_api: std::collections::HashSet<usize>,
}

impl Default for OrchestraRun {
    fn default() -> Self {
        OrchestraRun {
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            goal: String::new(),
            plan: None,
            states: HashMap::new(),
            logs: HashMap::new(),
            status: String::new(),
            summary: None,
            error: None,
            running: false,
            planning: false,
            view_tab: 0,
            auto_run_after_plan: false,
            expanded_worker_api: std::collections::HashSet::new(),
        }
    }
}

/// Стан діалогів і дрібниць інтерфейсу.
pub struct UiState {
    pub tab: Tab,
    pub settings: bool,
    pub complex: bool,
    pub complex_task: String,
    /// Перемикач «Автономно» в композері.
    pub autonomous: bool,
    /// Автономна робота починається з окремого етапу планування.
    pub plan_first: bool,
    pub complex_timed: bool,
    pub complex_minutes: String,
    pub complex_rounds: u32,
    pub palette: bool,
    pub palette_q: String,
    pub palette_sel: usize,
    pub rename: Option<(usize, String)>,
    pub confirm_delete: Option<usize>,
    pub new_mcp: (String, String, String),
    pub mcp_edit: Option<usize>,
    pub mcp_url: String,
    pub mcp_env: String,
    pub mcp_cwd: String,
    pub mcp_headers: String,
    pub mcp_http_mode: bool,
    pub plan_input: String,
    pub show_n: usize,
    pub focus_input: bool,
    /// Підтвердження старту бекенда при зайнятому GPU: (індекс, пресет).
    pub confirm_start: Option<(usize, Option<String>)>,
    /// «Відкотити до повідомлення i» — чекає підтвердження.
    pub confirm_rewind: Option<usize>,
    /// Вибраний рядок підказок поля вводу (/команди, @файли).
    pub suggest_sel: usize,
    pub backend_preset: Vec<usize>,
    pub ollama_pick: String,
    pub conn_test: Option<String>,
    /// Вікно «Підключення до ШІ».
    pub connect: bool,
    pub session_q: String,
    pub settings_page: usize,
    /// Вузьке вікно: сайдбар ховається, відкривається кнопкою ☰.
    pub compact: bool,
    pub side_open: bool,
    /// Крок плану, що редагується: (індекс, текст).
    pub plan_edit: Option<(usize, String)>,
    /// Активна сесія минулого кадру (щоб скинути стан, прив'язаний до індексів).
    pub last_active: u32,
    /// Вікно «Моделі».
    pub models: bool,
    /// Модалка інспектора контекстного вікна.
    pub context_modal: bool,
    /// Модалка мультиагентного оркестратора.
    pub orchestra: bool,
    /// Вкладка та стан модалки «Підключення до ШІ».
    pub connect_tab: u8,
    pub connect_q: String,
    pub connect_draft: crate::config::ProviderProfile,
    pub connect_show_key: bool,
    /// Форма додавання / редагування провайдера в Налаштуваннях → Підключення.
    pub prov_form_open: bool,
    pub prov_edit: Option<usize>,
    pub prov_draft: crate::config::ProviderProfile,
    /// Модалка інспектора git diff: (заголовок, diff).
    pub diff_modal: Option<(String, String)>,
    /// Рядок пошуку в чаті (Ctrl+F).
    pub chat_search: bool,
    pub chat_search_q: String,
    pub chat_search_focus: bool,
}

/// Стан безвитратного хука візуального QA (`DAMASK_SNAPSHOT_DIR`).
struct SnapQa {
    dir: std::path::PathBuf,
    stage: u8,
    frames: u8,
    waiting: bool,
}

pub struct DamaskApp {
    pub cfg: Config,
    pub input: String,
    pub attach: Vec<String>,
    /// Черга повідомлень: (session id, текст, вкладення) — кожне йде у свою сесію.
    pub queue: Vec<(u32, String, Vec<String>)>,
    pub run: Option<Run>,
    pub events: VecDeque<EvItem>,
    pub ask: Option<(String, String, mpsc::Sender<Approval>)>,
    /// session id → (токенів у контексті, ток/с)
    pub usage: HashMap<u32, (u32, f32)>,
    pub models: Vec<String>,
    models_rx: Option<mpsc::Receiver<Result<Vec<String>, String>>>,
    pub mcp: Arc<Mutex<McpPool>>,
    pub mcp_status: Vec<McpStatus>,
    mcp_at: Instant,
    pub project: ProjectInfo,
    pub monitor: Arc<Monitor>,
    pub backends: Vec<BackendStatus>,
    backends_rx: Option<mpsc::Receiver<Vec<BackendStatus>>>,
    backends_at: Option<Instant>,
    action_rx: (mpsc::Sender<String>, mpsc::Receiver<String>),
    pub last_error: Option<String>,
    /// Сесія, в якій сталася `last_error` (картка помилки й «Повторити» — лише в ній).
    error_sid: Option<u32>,
    pub toast: Option<(String, Instant)>,
    pub ui: UiState,
    title: String,
    pub conn: Conn,
    pub found: Vec<Found>,
    pub scanning: bool,
    discover_rx: Option<mpsc::Receiver<Vec<Found>>>,
    auto_connect_pending: bool,
    auto_tried: bool,
    /// Тестовий хук MK_SEND: надіслати текст, щойно з'явиться з'єднання.
    pending_send: Option<String>,
    /// session id → задача, для якої складено план (для «Виконати за планом»).
    pub plan_task: HashMap<u32, String>,
    /// Коли востаннє успішно завершено задачу (маскот кілька секунд радіє).
    pub done_at: Option<Instant>,
    /// Менеджер моделей: маніфест, завантаження.
    pub mm: model_manager::State,
    /// Кеш декодованих текстур для inline-скріншотів і зображень у чаті.
    pub img_cache: std::cell::RefCell<HashMap<String, Option<(egui::TextureHandle, [usize; 2])>>>,
    /// Живий стан мультиагентного оркестратора.
    pub orch: OrchestraRun,
    /// Стан git робочої теки проєкту.
    pub git: Option<crate::project::GitSummary>,
    git_rx: Option<mpsc::Receiver<Option<crate::project::GitSummary>>>,
    snap_qa: Option<SnapQa>,
}

fn now_hm() -> String {
    // локальний час без chrono: секунди доби з урахуванням зсуву часового поясу недоступні в std,
    // тому показуємо час від старту застосунку, якщо не вдасться — UTC.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let local = secs as i64 + tz_offset_secs();
    let d = local.rem_euclid(86_400);
    format!("{:02}:{:02}", d / 3600, d / 60 % 60)
}

#[cfg(windows)]
fn tz_offset_secs() -> i64 {
    #[repr(C)]
    struct Tzi {
        bias: i32,
        rest: [u8; 168],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(tz: *mut Tzi) -> u32;
    }
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        let mut t = Tzi { bias: 0, rest: [0; 168] };
        let r = unsafe { GetTimeZoneInformation(&mut t) };
        // daylight bias лежить у rest[164..168] (DaylightBias); стандартний — у [80..84]
        let std_bias = i32::from_le_bytes(t.rest[80..84].try_into().unwrap_or([0; 4]));
        let dl_bias = i32::from_le_bytes(t.rest[164..168].try_into().unwrap_or([0; 4]));
        let extra = if r == 2 { dl_bias } else { std_bias };
        -((t.bias + extra) as i64) * 60
    })
}

#[cfg(not(windows))]
fn tz_offset_secs() -> i64 {
    0
}

/// Відкрити файл/папку в системі (провідник, редактор за замовчуванням).
pub fn open_path(p: &std::path::Path) {
    let _ = std::process::Command::new("explorer").arg(p).spawn();
}

impl DamaskApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::setup(&cc.egui_ctx);
        let cfg = Config::load();
        crate::i18n::set(crate::i18n::Lang::from_code(&cfg.ui.lang));
        let cwd = cfg.active_session().map(|s| s.cwd_path()).unwrap_or_default();
        let ctx = cc.egui_ctx.clone();
        let monitor = sysmon::spawn(move |_detailed| ctx.request_repaint());
        if let Ok(mut p) = monitor.disk_path.lock() {
            *p = cwd.to_string_lossy().to_string();
        }
        let n_back = cfg.backends.len();
        let mut app = DamaskApp {
            project: ProjectInfo::scan(&cwd),
            cfg,
            input: String::new(),
            attach: Vec::new(),
            queue: Vec::new(),
            run: None,
            events: VecDeque::new(),
            ask: None,
            usage: HashMap::new(),
            models: Vec::new(),
            models_rx: None,
            mcp: Arc::new(Mutex::new(McpPool::default())),
            mcp_status: Vec::new(),
            mcp_at: Instant::now(),
            monitor,
            backends: Vec::new(),
            backends_rx: None,
            backends_at: None,
            action_rx: mpsc::channel(),
            last_error: None,
            error_sid: None,
            toast: None,
            ui: UiState {
                tab: Tab::Plan,
                settings: false,
                complex: false,
                complex_task: String::new(),
                autonomous: false,
                plan_first: true,
                complex_timed: false,
                complex_minutes: "30".into(),
                complex_rounds: 12,
                palette: false,
                palette_q: String::new(),
                palette_sel: 0,
                rename: None,
                confirm_delete: None,
                new_mcp: Default::default(),
                mcp_edit: None,
                mcp_url: String::new(),
                mcp_env: String::new(),
                mcp_cwd: String::new(),
                mcp_headers: String::new(),
                mcp_http_mode: false,
                plan_input: String::new(),
                show_n: 80,
                focus_input: true,
                confirm_start: None,
                confirm_rewind: None,
                suggest_sel: 0,
                backend_preset: vec![0; n_back],
                ollama_pick: String::new(),
                conn_test: None,
                connect: false,
                session_q: String::new(),
                settings_page: 0,
                compact: false,
                side_open: false,
                plan_edit: None,
                last_active: 0,
                models: false,
                context_modal: false,
                orchestra: false,
                connect_tab: 0,
                connect_q: String::new(),
                connect_draft: crate::config::ProviderProfile {
                    name: String::new(),
                    base_url: String::new(),
                    api_key: String::new(),
                    model: String::new(),
                    ctx_tokens: 131072,
                    curated_models: Vec::new(),
                },
                connect_show_key: false,
                prov_form_open: false,
                prov_edit: None,
                prov_draft: crate::config::ProviderProfile {
                    name: String::new(),
                    base_url: String::new(),
                    api_key: String::new(),
                    model: String::new(),
                    ctx_tokens: 131072,
                    curated_models: Vec::new(),
                },
                diff_modal: None,
                chat_search: false,
                chat_search_q: String::new(),
                chat_search_focus: false,
            },
            title: String::new(),
            conn: Conn::Checking,
            found: Vec::new(),
            scanning: false,
            discover_rx: None,
            auto_connect_pending: false,
            auto_tried: false,
            pending_send: std::env::var("MK_SEND").ok().filter(|s| !s.is_empty()),
            plan_task: HashMap::new(),
            done_at: None,
            mm: model_manager::State::default(),
            img_cache: std::cell::RefCell::new(HashMap::new()),
            orch: OrchestraRun::default(),
            git: None,
            git_rx: None,
            snap_qa: std::env::var_os("DAMASK_SNAPSHOT_DIR").filter(|v| !v.is_empty()).map(|v| SnapQa {
                dir: std::path::PathBuf::from(v),
                stage: 0,
                frames: 0,
                waiting: false,
            }),
        };
        cc.egui_ctx.set_zoom_factor(app.cfg.ui.scale);
        if std::env::var_os("MK_MODELS").is_some() {
            // тестовий хук: одразу відкрити менеджер моделей
            model_manager::open(&mut app);
        }
        for w in config::take_load_warnings() {
            app.event(EvKind::Error, w.clone());
            app.toast(format!("⚠ {w}"));
        }
        // для скріншот-тестів: MK_INPUT — текст у полі вводу (без надсилання)
        if let Ok(v) = std::env::var("MK_INPUT") {
            app.input = v;
            app.ui.focus_input = true;
        }
        // для скріншот-тестів: MK_OPEN=settings[:N]|connect|system|palette|complex
        if let Ok(v) = std::env::var("MK_OPEN") {
            let (what, n) = v.split_once(':').map(|(a, b)| (a.to_string(), b.parse().unwrap_or(0))).unwrap_or((v.clone(), 0));
            match what.as_str() {
                "settings" => {
                    app.ui.settings = true;
                    app.ui.settings_page = n;
                }
                "connect" => app.ui.connect = true,
                "system" => {
                    app.cfg.show_right = true;
                    app.ui.tab = Tab::System;
                }
                "palette" => app.ui.palette = true,
                "complex" => app.ui.complex = true,
                "auto" => app.ui.autonomous = true,
                _ => {}
            }
        }
        app.fetch_models();
        app.refresh_git();
        app
    }

    // ---- доступ до сесій -------------------------------------------------
    pub fn active(&self) -> &config::Session {
        let i = self.cfg.active.min(self.cfg.sessions.len() - 1);
        &self.cfg.sessions[i]
    }
    pub fn active_mut(&mut self) -> &mut config::Session {
        let i = self.cfg.active.min(self.cfg.sessions.len() - 1);
        &mut self.cfg.sessions[i]
    }
    fn session_by_id(&mut self, id: u32) -> Option<&mut config::Session> {
        self.cfg.sessions.iter_mut().find(|s| s.id == id)
    }
    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }
    pub fn running_here(&self) -> bool {
        self.run.as_ref().map(|r| r.session_id == self.active().id).unwrap_or(false)
    }

    /// Помилка останнього запуску, якщо він був в активній сесії.
    pub fn active_error(&self) -> Option<&str> {
        self.last_error.as_deref().filter(|_| self.error_sid == Some(self.active().id))
    }

    /// Якщо моделі сесії нема в списку сервера — підставити доступну (лише цій сесії, не всім).
    fn fit_model(&mut self, sid: u32) {
        if self.models.is_empty() {
            return;
        }
        let Some(cur) = self.cfg.sessions.iter().find(|s| s.id == sid).map(|s| s.model.clone()) else { return };
        if self.models.contains(&cur) {
            return;
        }
        let f = Found { name: String::new(), base: String::new(), models: self.models.clone() };
        if let Some(m) = discover::pick_model(&f, &cur) {
            if let Some(s) = self.session_by_id(sid) {
                s.model = m;
            }
            self.save_cfg();
        }
    }

    pub fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    pub fn event(&mut self, kind: EvKind, text: impl Into<String>) {
        self.events.push_back(EvItem { time: now_hm(), kind, text: text.into() });
        while self.events.len() > 300 {
            self.events.pop_front();
        }
    }

    pub fn save_cfg(&self) {
        let _ = self.cfg.save();
    }

    pub fn save_active(&self) {
        let _ = config::save_session(self.active());
    }

    /// Завантажити та закешувати текстуру зображення (PNG/JPEG) для inline-перегляду в чаті.
    pub fn get_image_tex(&self, ctx: &egui::Context, path: &str) -> Option<(egui::TextureHandle, [usize; 2])> {
        if let Some(cached) = self.img_cache.borrow().get(path) {
            return cached.clone();
        }
        let loaded = image::open(path).ok().map(|img| {
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(format!("media:{path}"), color_img, egui::TextureOptions::LINEAR);
            (tex, size)
        });
        self.img_cache.borrow_mut().insert(path.to_string(), loaded.clone());
        loaded
    }

    /// Декодувати та закешувати текстуру з data-URL зображення для мініатюр у чаті.
    pub fn get_data_url_tex(&self, ctx: &egui::Context, key: &str, data_url: &str) -> Option<(egui::TextureHandle, [usize; 2])> {
        if let Some(cached) = self.img_cache.borrow().get(key) {
            return cached.clone();
        }
        let loaded = data_url
            .split_once("base64,")
            .and_then(|(_, b64)| b64_decode(b64.trim()))
            .and_then(|bytes| image::load_from_memory(&bytes).ok())
            .map(|img| {
                let rgba = img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                let tex = ctx.load_texture(key, color_img, egui::TextureOptions::LINEAR);
                (tex, size)
            });
        self.img_cache.borrow_mut().insert(key.to_string(), loaded.clone());
        loaded
    }

    /// Вставити зображення з буфера обміну як тимчасовий PNG і прикріпити до повідомлення.
    pub fn paste_clipboard_image(&mut self) -> bool {
        let Ok(mut cb) = arboard::Clipboard::new() else {
            return false;
        };
        let Ok(img) = cb.get_image() else {
            return false;
        };
        let Some(rgba) = image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned()) else {
            return false;
        };
        let dir = std::env::temp_dir().join("damask-screenshots");
        let _ = std::fs::create_dir_all(&dir);
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = dir.join(format!("paste_{unix_ms}.png"));
        if rgba.save(&path).is_err() {
            return false;
        }
        self.attach.push(path.to_string_lossy().to_string());
        self.toast(l!("📋 Pasted image from clipboard", "📋 Вставлено зображення з буфера"));
        true
    }

    /// Асинхронно синхронізувати пул MCP-серверів із поточним конфігом.
    pub fn sync_mcp(&self) {
        let pool = self.mcp.clone();
        let servers = self.cfg.mcp_servers.clone();
        std::thread::Builder::new()
            .name("mcp-sync".into())
            .spawn(move || {
                if let Ok(mut p) = pool.lock() {
                    p.sync(&servers);
                }
            })
            .ok();
    }

    /// Перезапустити один MCP-сервер у фоні.
    pub fn restart_mcp(&self, name: String) {
        let pool = self.mcp.clone();
        let servers = self.cfg.mcp_servers.clone();
        let tx = self.action_rx.0.clone();
        std::thread::Builder::new()
            .name("mcp-restart".into())
            .spawn(move || {
                if let Ok(mut p) = pool.lock() {
                    p.restart(&name);
                    p.sync(&servers);
                    let _ = tx.send(lf!("MCP restarted: {name}", "MCP перезапущено: {name}"));
                }
            })
            .ok();
    }

    // ---- запуск агента ---------------------------------------------------
    pub fn start(&mut self, job: Job, ctx: &egui::Context) {
        let sid = self.active().id;
        self.start_for(sid, job, ctx);
    }

    /// Запустити задачу в конкретній сесії (за id — індекси змінюються при видаленні).
    pub fn start_for(&mut self, sid: u32, job: Job, ctx: &egui::Context) {
        if self.run.is_some() {
            match job {
                Job::Turn { text, images } => {
                    self.queue.push((sid, text, images));
                }
                _ => self.toast(l!("The agent is busy — wait for it to finish or stop it (Esc)", "Агент зараз працює — дочекайся завершення або зупини (Esc)")),
            }
            return;
        }
        let Some(idx) = self.cfg.sessions.iter().position(|s| s.id == sid) else { return };
        self.last_error = None;
        self.error_sid = None;
        self.fit_model(sid);
        let complex = matches!(job, Job::Complex { .. });
        let planning = matches!(job, Job::Plan { .. });
        if complex || planning {
            self.cfg.show_right = true;
            self.ui.tab = Tab::Plan;
        }
        // легкий клон налаштувань без історій усіх сесій
        let sessions = std::mem::take(&mut self.cfg.sessions);
        let wcfg = self.cfg.clone();
        self.cfg.sessions = sessions;
        let s = self.cfg.sessions[idx].clone();
        let project = if idx == self.cfg.active { self.project.clone() } else { ProjectInfo::scan(&s.cwd_path()) };
        let pool = self.mcp.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let c2 = cancel.clone();
        let ctx2 = ctx.clone();
        std::thread::Builder::new()
            .name("agent".into())
            .spawn(move || worker(wcfg, s, project, pool, c2, tx, ctx2, job))
            .expect("agent thread");
        self.run = Some(Run {
            rx,
            cancel,
            started: Instant::now(),
            session_id: sid,
            complex,
            planning,
            status: l!("starting…", "старт…").into(),
            stop_at: None,
            saved_at: Instant::now(),
            live_text: String::new(),
            live_reason: String::new(),
            pending: Vec::new(),
            finished: false,
            cancelled: false,
        });
        self.ui.tab = if complex { Tab::Plan } else { self.ui.tab };
    }

    pub fn stop(&mut self) {
        if let Some(r) = &mut self.run {
            r.cancel.store(true, Ordering::Relaxed);
            r.stop_at.get_or_insert_with(Instant::now);
            r.status = l!("stopping…", "зупиняю…").into();
        }
        if let Some((_, _, tx)) = self.ask.take() {
            let _ = tx.send(Approval::No);
        }
        self.queue.clear();
    }

    fn poll_run(&mut self, ctx: &egui::Context) {
        let Some(mut run) = self.run.take() else { return };
        let mut done = false;
        loop {
            match run.rx.try_recv() {
                Ok(ev) => self.apply_event(&mut run, ev),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        // канал закрився без Finished: потік агента впав (panic) — це помилка, а не успіх
        if done && !run.finished && run.stop_at.is_none() {
            let e = l!("The agent stopped unexpectedly (internal error). The conversation so far is kept.", "Агент несподівано зупинився (внутрішня помилка). Розмову досі збережено.").to_string();
            self.event(EvKind::Error, e.clone());
            self.last_error = Some(e);
            self.error_sid = Some(run.session_id);
        }
        // зупинка не дочекалась воркера (блокуюче читання) — від'єднуємось
        let detach = run.stop_at.map(|t| t.elapsed() > Duration::from_secs(4)).unwrap_or(false);
        if done || run.finished || detach {
            self.finish(run, ctx);
        } else {
            self.run = Some(run);
        }
    }

    fn apply_event(&mut self, run: &mut Run, ev: AgentEvent) {
        let sid = run.session_id;
        match ev {
            AgentEvent::Status(s) => run.status = s,
            AgentEvent::Delta(t) => run.live_text.push_str(&t),
            AgentEvent::ReasoningDelta(r) => run.live_reason.push_str(&r),
            AgentEvent::Msg(m) => {
                if m.role == "assistant" {
                    run.live_text.clear();
                    run.live_reason.clear();
                }
                if m.role == "tool" {
                    let id = m.tool_call_id.clone().unwrap_or_default();
                    run.pending.retain(|p| p.0 != id);
                    let name = m.name.clone().unwrap_or_default();
                    let out = m.content.as_text();
                    let bad = chat::is_error_output(&out);
                    let ms = m.ms;
                    self.event(if bad { EvKind::Error } else { EvKind::Tool }, lf!("{name} · {:.1}s {}", "{name} · {:.1}с {}", ms as f32 / 1000.0, if bad { "✗" } else { "✓" }));
                }
                if let Some(s) = self.session_by_id(sid) {
                    s.history.push(m);
                }
                // довгі (автономні) запуски: час від часу зберігати історію, щоб збій чи вбитий процес не стер усю роботу
                if run.saved_at.elapsed() > Duration::from_secs(20) {
                    run.saved_at = Instant::now();
                    if let Some(s) = self.cfg.sessions.iter().find(|s| s.id == sid) {
                        let _ = config::save_session(s);
                    }
                }
            }
            AgentEvent::ToolStart { id, name, args } => {
                run.status = format!("{name}: {}", crate::tools::summarize_args(&name, &args));
                run.pending.push((id, name, args, Instant::now()));
            }
            AgentEvent::Usage { prompt, completion, tps } => {
                self.usage.insert(sid, (prompt + completion, tps));
            }
            AgentEvent::Todos(t) => {
                let done = agent::todos_done(&t);
                let total = t.len();
                if let Some(s) = self.session_by_id(sid) {
                    s.todos = t;
                }
                if self.cfg.ui.auto_panel && total > 1 && !self.cfg.show_right {
                    self.cfg.show_right = true;
                    self.ui.tab = Tab::Plan;
                }
                self.event(EvKind::Plan, lf!("plan: {done}/{total}", "план: {done}/{total}"));
            }
            AgentEvent::Compacted { before, after, summarized } => {
                let how = if summarized { l!("summary", "саммарі") } else { l!("masking old outputs", "маскування старих виводів") };
                self.event(EvKind::Info, lf!("context compacted ({how}): {} → {}", "контекст стиснено ({how}): {} → {}", theme::fmt_tokens(before), theme::fmt_tokens(after)));
            }
            AgentEvent::Progress(p) => {
                run.status = p.clone();
                self.event(EvKind::Plan, p);
            }
            AgentEvent::Ask { tool, detail, reply } => self.ask = Some((tool, detail, reply)),
            AgentEvent::Error(e) => {
                self.event(EvKind::Error, e.clone());
                self.last_error = Some(e);
                self.error_sid = Some(sid);
            }
            AgentEvent::HistorySync { history, todos } => {
                if let Some(s) = self.session_by_id(sid) {
                    s.history = history;
                    s.todos = todos;
                }
            }
            AgentEvent::Finished { cancelled } => {
                run.finished = true;
                run.cancelled = cancelled;
            }
        }
    }

    fn finish(&mut self, run: Run, ctx: &egui::Context) {
        let sid = run.session_id;
        if let Some(s) = self.session_by_id(sid) {
            agent::repair_history(&mut s.history);
            let _ = config::save_session(s);
        }
        self.ask = None;
        self.refresh_git();
        let secs = run.started.elapsed().as_secs();
        // довга робота завершилась, а вікно у фоні — привернути увагу (мигання на панелі задач)
        if secs >= 20 && !ctx.input(|i| i.focused) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        let cancelled = run.cancelled || run.stop_at.is_some();
        if cancelled {
            self.event(EvKind::Info, l!("stopped by user", "зупинено користувачем"));
        } else if self.last_error.is_none() {
            self.done_at = Some(Instant::now());
            let plan_ready = run.planning && self.plan_task.contains_key(&sid) && self.session_by_id(sid).map(|s| s.todos.iter().any(|t| t.status != agent::TodoStatus::Done)).unwrap_or(false);
            if run.complex {
                self.plan_task.remove(&sid);
                self.toast(lf!("✓ Autonomous run finished · {}", "✓ Автономну роботу завершено · {}", theme::fmt_dur(secs)));
            } else if plan_ready {
                self.toast(l!("Plan is ready — review it and press Run plan", "План готовий — перевір і натисни «Виконати за планом»"));
            } else {
                self.toast(lf!("✓ Done · {}", "✓ Готово · {}", theme::fmt_dur(secs)));
            }
        }
        if !self.queue.is_empty() && (cancelled || self.last_error.is_some()) {
            let n = self.queue.len();
            self.queue.clear();
            self.event(EvKind::Info, lf!("queue ({n}) cancelled: the task was stopped or failed", "черга ({n}) скасована: задачу зупинено або сталася помилка"));
        }
        // наступне з черги — у ту сесію, з якої його надіслали (якщо вона ще існує)
        // усі запити цієї сесії з черги — одним повідомленням: модель читає їх разом
        self.queue.retain(|q| self.cfg.sessions.iter().any(|s| s.id == q.0));
        if let Some(qsid) = self.queue.first().map(|q| q.0) {
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue).into_iter().partition(|q| q.0 == qsid);
            self.queue = rest;
            let mut images = Vec::new();
            let texts: Vec<String> = mine.into_iter().map(|(_, t, im)| { images.extend(im); t }).collect();
            // спершу всі запити (видимі), потім спільний блок прикріплених файлів
            let cwd = self.cfg.sessions.iter().find(|s| s.id == qsid).map(|s| s.cwd_path()).unwrap_or_default();
            let text = project::expand_mentions(&cwd, &texts.join("\n\n"));
            self.start_for(qsid, Job::Turn { text, images }, ctx);
        }
    }

    // ---- дії користувача -------------------------------------------------
    pub fn submit(&mut self, ctx: &egui::Context) {
        let text = self.input.trim().to_string();
        if text.is_empty() && self.attach.is_empty() {
            return;
        }
        self.input.clear();
        if text.starts_with('/') {
            self.slash(&text, ctx);
            return;
        }
        let images = std::mem::take(&mut self.attach);
        self.send_text(text, images, ctx);
    }

    /// Надіслати запит: назва сесії, @-файли, звичайний чи автономний режим.
    pub fn send_text(&mut self, text: String, images: Vec<String>, ctx: &egui::Context) {
        self.touch_active(chat::visible_user_text(&text));
        if self.is_running() {
            // у черзі — сирий текст: @файли прочитаються, коли черга дійде (свіжий вміст)
            let sid = self.active().id;
            self.queue.push((sid, text, images));
            return;
        }
        let text = project::expand_mentions(&self.active().cwd_path(), &text);
        if self.ui.autonomous {
            self.start_autonomous(text, images, ctx);
            return;
        }
        self.start(Job::Turn { text, images }, ctx);
    }

    /// Автономна робота: спершу план (за замовчуванням) або одразу повний цикл.
    pub fn start_autonomous(&mut self, task: String, images: Vec<String>, ctx: &egui::Context) {
        let id = self.active().id;
        self.plan_task.insert(id, task.clone());
        if self.ui.plan_first {
            self.start(Job::Plan { text: task, images }, ctx);
        } else {
            let (minutes, rounds) = self.complex_limits();
            self.start(Job::Complex { task, images, minutes, rounds }, ctx);
        }
    }

    fn complex_limits(&self) -> (Option<f64>, u32) {
        let minutes = if self.ui.complex_timed { self.ui.complex_minutes.trim().replace(',', ".").parse::<f64>().ok().filter(|m| *m > 0.0) } else { None };
        let rounds = if minutes.is_some() { self.ui.complex_rounds.max(30) } else { self.ui.complex_rounds };
        (minutes, rounds)
    }

    /// Чи є в активній сесії план, який можна виконати.
    pub fn can_execute_plan(&self) -> bool {
        !self.is_running() && self.active().todos.iter().any(|t| t.status != agent::TodoStatus::Done)
    }

    /// Етап 2: виконати складений план автономно до кінця.
    pub fn execute_plan(&mut self, ctx: &egui::Context) {
        if !self.can_execute_plan() {
            return;
        }
        let id = self.active().id;
        let task = self.plan_task.get(&id).cloned().unwrap_or_else(|| l!("Carry out the plan to the end.", "Виконай план до кінця.").into());
        let (minutes, rounds) = self.complex_limits();
        self.active_mut().updated = config::unix_now();
        self.start(Job::Complex { task, images: Vec::new(), minutes, rounds }, ctx);
    }

    /// Оновити час сесії; перший запит дає їй назву (як у Claude).
    pub fn touch_active(&mut self, text: &str) {
        let s = self.active_mut();
        s.updated = config::unix_now();
        let untitled = is_untitled(&s.name);
        if untitled && !s.history.iter().any(|m| m.role == "user") {
            let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or(text).trim();
            s.name = panels::short(line, 42);
        }
        self.save_cfg();
    }

    pub fn slash(&mut self, cmd: &str, ctx: &egui::Context) {
        let (name, arg) = cmd.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((cmd, ""));
        match name {
            "/clear" => self.clear_session(),
            "/compact" => self.start(Job::Compact, ctx),
            "/context" => self.ui.context_modal = true,
            "/orchestra" => self.ui.orchestra = true,
            "/retry" => self.retry(ctx),
            "/undo" => match self.active().history.iter().rposition(|m| m.role == "user" && !m.auto) {
                Some(i) if !self.running_here() => self.ui.confirm_rewind = Some(i),
                _ => self.toast(l!("Nothing to rewind", "Нема чого відкочувати")),
            },
            "/model" if !arg.is_empty() => {
                self.active_mut().model = arg.to_string();
                self.save_cfg();
                self.toast(lf!("Model: {arg}", "Модель: {arg}"));
            }
            "/think" => match ThinkingLevel::parse(arg) {
                Some(l) => {
                    self.active_mut().thinking = l;
                    self.save_cfg();
                    self.toast(l.label());
                }
                None => self.toast(l!("Usage: /think none|low|medium|high", "Використання: /think none|low|medium|high")),
            },
            "/cwd" => self.pick_folder(),
            "/export" => self.export(),
            "/diff" => self.open_diff(if arg.is_empty() { None } else { Some(arg.to_string()) }),
            "/fork" => self.fork_session(),
            "/complex" => {
                if arg.is_empty() {
                    self.ui.autonomous = true;
                    self.toast(l!("Autonomous mode on — describe the task", "Автономний режим увімкнено — опиши задачу"));
                } else if self.is_running() {
                    // автономну задачу в чергу не поставиш — повернути текст у поле вводу, а не загубити
                    self.input = cmd.to_string();
                    self.toast(l!("The agent is busy — wait for it to finish or stop it (Esc)", "Агент зараз працює — дочекайся завершення або зупини (Esc)"));
                } else {
                    self.touch_active(arg);
                    self.start_autonomous(arg.to_string(), Vec::new(), ctx);
                }
            }
            "/help" | "/" => self.toast(l!("Commands: /clear /compact /context /orchestra /diff /fork /retry /undo /model /think /cwd /export /complex + your own from .damask/commands", "Команди: /clear /compact /context /orchestra /diff /fork /retry /undo /model /think /cwd /export /complex + власні з .damask/commands")),
            // «/usr/bin/x не працює» — це текст, а не команда
            _ if looks_like_path(name) => {
                let images = std::mem::take(&mut self.attach);
                self.send_text(cmd.to_string(), images, ctx);
            }
            _ => {
                let key = name.trim_start_matches('/').to_lowercase();
                match self.project.commands.iter().find(|c| c.name == key).cloned() {
                    Some(c) => {
                        // у бульбашці — «/команда аргументи», модель отримує розгорнутий текст
                        let body = project::expand_command(&c.body, arg);
                        self.send_text(format!("{}{}{body}", cmd.trim(), project::COMMAND_MARK), Vec::new(), ctx);
                    }
                    None => {
                        // текст не губимо: можна виправити команду
                        self.input = cmd.to_string();
                        self.toast(lf!("Unknown command {name}. Custom commands live in .damask/commands/<name>.md", "Невідома команда {name}. Свої команди — у .damask/commands/<назва>.md"));
                    }
                }
            }
        }
    }

    pub fn retry(&mut self, ctx: &egui::Context) {
        if self.is_running() {
            return;
        }
        let h = &self.active().history;
        let Some(i) = h.iter().rposition(|m| m.role == "user" && !m.auto) else { return };
        let (text, kind) = retry_request(&h[i].content.as_text());
        // прикріплені зображення живуть у повідомленні як data-URL; агент приймає шляхи — розгорнути у тимчасові файли
        let urls: Vec<String> = match &h[i].content {
            openai::Content::Parts(ps) => ps.iter().filter_map(|p| match p {
                openai::Part::ImageUrl { image_url } => Some(image_url.url.clone()),
                _ => None,
            }).collect(),
            _ => Vec::new(),
        };
        let dir = std::env::temp_dir().join("damask-retry");
        let images: Vec<String> = urls.iter().enumerate().filter_map(|(n, u)| data_url_to_file(u, &dir, n)).collect();
        let sid = self.active().id;
        let n = self.truncate_from(i);
        if n > 0 {
            self.event(EvKind::Info, lf!("Retry: files restored — {n}", "Повтор: повернуто файлів — {n}"));
            self.toast(lf!("↶ Files restored before retry: {n}", "↶ Перед повтором повернуто файлів: {n}"));
        }
        // хід повторюємо в тому ж режимі: планування (без права на запис), автономна робота чи звичайний
        let job = match kind {
            RetryKind::Plan => {
                self.plan_task.insert(sid, text.clone());
                Job::Plan { text, images }
            }
            RetryKind::Complex => {
                let (minutes, rounds) = self.complex_limits();
                Job::Complex { task: text, images, minutes, rounds }
            }
            RetryKind::Turn => Job::Turn { text, images },
        };
        self.start(job, ctx);
    }

    /// Обрізати історію активної сесії з повідомлення i. Спершу повертає файли прибраних ходів:
    /// їхні контрольні точки зникають разом з повідомленнями, і пізніше оригінали вже не відновити.
    /// Повертає кількість відновлених файлів.
    fn truncate_from(&mut self, i: usize) -> usize {
        let sid = self.active().id;
        let n = checkpoint::restore_many(sid, self.checkpoints_from(i)).len();
        let s = self.active_mut();
        s.history.truncate(i);
        let has_plan = s.history.iter().any(|m| m.role == "user" && m.content.as_text().contains(PLANNING_MARK));
        if !has_plan {
            self.plan_task.remove(&sid);
        }
        self.save_active();
        self.prune_checkpoints();
        n
    }

    /// Повернути текст повідомлення i в поле вводу й прибрати все після нього (з файлами — див. truncate_from).
    pub fn edit_from(&mut self, i: usize) -> usize {
        if self.running_here() {
            return 0;
        }
        let Some(m) = self.active().history.get(i) else { return 0 };
        self.input = chat::visible_user_text(&m.content.as_text()).to_string();
        let n = self.truncate_from(i);
        self.ui.focus_input = true;
        n
    }

    pub fn sidebar_visible(&self) -> bool {
        !self.ui.compact || self.ui.side_open
    }

    /// Настрій маскота за поточним станом агента.
    pub fn mood(&self) -> theme::Mood {
        use theme::Mood;
        if self.ask.is_some() {
            return Mood::Asking;
        }
        if let Some(run) = &self.run {
            return match run.pending.first().map(|p| crate::tools::canonical_name(&p.1)) {
                Some("read" | "ls" | "grep" | "fetch") => Mood::Reading,
                Some("write" | "edit" | "todo") => Mood::Writing,
                Some(_) => Mood::Running,
                None if !run.live_text.is_empty() => Mood::Writing,
                None => Mood::Thinking,
            };
        }
        if self.active_error().is_some() {
            return Mood::Error;
        }
        if self.done_at.is_some_and(|t| t.elapsed() < Duration::from_secs(6)) {
            return Mood::Happy;
        }
        Mood::Idle
    }

    /// Контрольні точки ходів, починаючи з повідомлення i.
    pub fn checkpoints_from(&self, i: usize) -> Vec<u64> {
        self.active().history.iter().skip(i).filter(|m| m.role == "user" && m.cp > 0).map(|m| m.cp).collect()
    }

    /// Скільки файлів поверне відкат до повідомлення i.
    pub fn rewind_file_count(&self, i: usize) -> usize {
        let sid = self.active().id;
        self.checkpoints_from(i).into_iter().map(|cp| checkpoint::count(&checkpoint::turn_dir(sid, cp))).sum()
    }

    /// Відкотити файли й розмову до повідомлення i (текст запиту повертається в поле вводу).
    pub fn rewind(&mut self, i: usize) {
        if self.running_here() {
            self.toast(l!("Stop the agent first", "Спершу зупини агента"));
            return;
        }
        let n = self.edit_from(i);
        self.event(EvKind::Info, lf!("Rewind: files restored — {n}", "Відкат: повернуто файлів — {n}"));
        self.toast(if n == 0 { l!("Conversation rewound (no files changed)", "Розмову відкочено (файли не змінювались)").to_string() } else { lf!("↶ Files rewound: {n}", "↶ Відкочено файлів: {n}") });
    }

    /// Прибрати точки ходів, яких уже нема в історії.
    fn prune_checkpoints(&self) {
        let s = self.active();
        let keep: Vec<u64> = s.history.iter().filter(|m| m.cp > 0).map(|m| m.cp).collect();
        let sid = s.id;
        std::thread::spawn(move || checkpoint::prune(sid, &keep));
    }

    pub fn clear_session(&mut self) {
        if self.running_here() {
            return;
        }
        let s = self.active_mut();
        s.history.clear();
        s.todos.clear();
        let id = s.id;
        checkpoint::remove_session(id);
        self.usage.remove(&id);
        self.plan_task.remove(&id);
        if self.error_sid == Some(id) {
            self.last_error = None;
        }
        self.save_active();
        self.toast(l!("Session history cleared", "Історію сесії очищено"));
    }

    pub fn new_session(&mut self) {
        // порожня сесія вже є — просто перейти в неї, без клонів «Нова сесія»
        if let Some(i) = self.cfg.sessions.iter().position(|s| s.history.is_empty() && s.todos.is_empty()) {
            self.cfg.sessions[i].updated = config::unix_now();
            self.switch_session(i);
            return;
        }
        let model = self.active().model.clone();
        let i = self.cfg.add_session(new_session_name(), &model);
        self.switch_session(i);
    }

    pub fn switch_session(&mut self, i: usize) {
        self.cfg.active = i.min(self.cfg.sessions.len() - 1);
        self.ui.show_n = 80;
        let sid = self.active().id;
        self.fit_model(sid);
        self.rescan_project();
        self.save_cfg();
        self.ui.focus_input = true;
    }

    pub fn delete_session(&mut self, i: usize) {
        if self.run.as_ref().map(|r| self.cfg.sessions.get(i).map(|s| s.id) == Some(r.session_id)).unwrap_or(false) {
            self.toast(l!("Stop the agent in this session first", "Спершу зупини агента в цій сесії"));
            return;
        }
        if let Some(id) = self.cfg.remove_session(i) {
            config::delete_session_file(id);
            checkpoint::remove_session(id);
            self.usage.remove(&id);
            self.plan_task.remove(&id);
            self.queue.retain(|q| q.0 != id);
            self.switch_session(self.cfg.active);
        }
    }

    /// Розгалужити активну сесію (повна копія історії й плану).
    pub fn fork_session(&mut self) {
        self.save_active();
        let src = self.active().clone();
        let next_id = self.cfg.sessions.iter().map(|s| s.id).max().unwrap_or(0).max(self.cfg.last_id) + 1;
        self.cfg.last_id = next_id;
        let forked = config::Session {
            id: next_id,
            name: format!("{} (fork)", src.name),
            model: src.model,
            thinking: src.thinking,
            cwd: src.cwd,
            history: src.history,
            todos: src.todos,
            updated: config::unix_now(),
        };
        if let Some(task) = self.plan_task.get(&src.id).cloned() {
            self.plan_task.insert(next_id, task);
        }
        self.cfg.sessions.push(forked);
        self.cfg.active = self.cfg.sessions.len() - 1;
        self.save_active();
        self.save_cfg();
        self.ui.show_n = 80;
        self.ui.focus_input = true;
        self.toast(l!("⑂ Session forked", "⑂ Сесію розгалужено"));
    }

    /// Відкрити модалку інспектора git diff для всього проєкту або окремого файлу.
    pub fn open_diff(&mut self, path: Option<String>) {
        let diff = crate::project::git_file_diff(&self.active().cwd_path(), path.as_deref());
        let title = path.unwrap_or_else(|| "Git Diff (HEAD)".to_string());
        self.ui.diff_modal = Some((title, diff));
    }

    /// Оновити git status у фоні для поточної теки активної сесії.
    pub fn refresh_git(&mut self) {
        let cwd = self.active().cwd_path();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("git-summary".into())
            .spawn(move || {
                let _ = tx.send(project::git_summary(&cwd));
            })
            .ok();
        self.git_rx = Some(rx);
    }

    pub fn rescan_project(&mut self) {
        let cwd = self.active().cwd_path();
        if let Ok(mut p) = self.monitor.disk_path.lock() {
            *p = cwd.to_string_lossy().to_string();
        }
        self.project = ProjectInfo::scan(&cwd);
        self.refresh_git();
    }

    pub fn pick_folder(&mut self) {
        let start = self.active().cwd_path();
        if let Some(dir) = rfd::FileDialog::new().set_directory(&start).pick_folder() {
            self.active_mut().cwd = dir.to_string_lossy().to_string();
            self.save_cfg();
            self.rescan_project();
            self.toast(lf!("Project folder: {}", "Папка проєкту: {}", dir.display()));
        }
    }

    pub fn attach_files(&mut self) {
        if let Some(files) = rfd::FileDialog::new().add_filter(l!("Images", "Зображення"), &["png", "jpg", "jpeg", "gif", "webp", "bmp"]).pick_files() {
            self.attach.extend(files.into_iter().map(|f| f.to_string_lossy().to_string()));
        }
    }

    pub fn export(&mut self) {
        let s = self.active();
        let mut md = lf!("# {}\n\nmodel: {} · folder: {}\n\n", "# {}\n\nмодель: {} · папка: {}\n\n", s.name, s.model, s.cwd_path().display());
        for m in &s.history {
            match m.role.as_str() {
                "user" if !m.auto => md.push_str(&lf!("## 👤 User\n\n{}\n\n", "## 👤 Користувач\n\n{}\n\n", m.content.as_text())),
                "assistant" => {
                    let t = m.content.as_text();
                    if !t.is_empty() {
                        md.push_str(&lf!("## 🤖 Agent\n\n{t}\n\n", "## 🤖 Агент\n\n{t}\n\n"));
                    }
                    for c in m.tool_calls.iter().flatten() {
                        md.push_str(&format!("> 🔧 `{}` {}\n", c.function.name, crate::tools::summarize_args(&c.function.name, &c.function.arguments)));
                    }
                }
                _ => {}
            }
        }
        let name = s.name.clone();
        if let Some(path) = rfd::FileDialog::new().set_file_name(format!("{name}.md")).add_filter("Markdown", &["md"]).save_file() {
            match std::fs::write(&path, md) {
                Ok(_) => self.toast(lf!("Exported: {}", "Експортовано: {}", path.display())),
                Err(e) => self.toast(lf!("Export failed: {e}", "Помилка експорту: {e}")),
            }
        }
    }

    pub fn fetch_models(&mut self) {
        self.conn = Conn::Checking;
        // користувач перевіряє свою адресу — фоновий автопошук уже не має її перезаписати
        self.auto_connect_pending = false;
        let api = self.cfg.api.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(openai::list_models(&api));
        });
        self.models_rx = Some(rx);
    }

    /// Пошук локальних серверів у фоні. `auto` — підключитись до першого знайденого.
    pub fn discover(&mut self, auto: bool) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.auto_connect_pending = auto;
        let cands = discover::candidates(&self.cfg);
        let key = self.cfg.api.api_key.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(discover::scan(cands, key));
        });
        self.discover_rx = Some(rx);
    }

    /// Підключитися до знайденого сервера (і моделі) — один клік.
    pub fn connect_to(&mut self, idx: usize, model: Option<String>) {
        let Some(f) = self.found.get(idx).cloned() else { return };
        // запізнілі відповіді попередніх перевірок/автопошуку не мають перебити цей вибір
        self.models_rx = None;
        self.auto_connect_pending = false;
        // ключ належить своєму серверу: не слати хмарний ключ на знайдений локальний сервер
        let same = |x: &str, y: &str| x.trim().trim_end_matches('/').eq_ignore_ascii_case(y.trim().trim_end_matches('/'));
        if !same(&self.cfg.api.base_url, &f.base) {
            let (old_base, old_key) = (self.cfg.api.base_url.clone(), self.cfg.api.api_key.clone());
            if !old_key.trim().is_empty() {
                // зберегти старий ключ у його провайдері, щоб не загубити
                match self.cfg.providers.iter_mut().find(|p| same(&p.base_url, &old_base)) {
                    Some(p) => p.api_key = old_key,
                    None => self.cfg.providers.push(config::ProviderProfile {
                        name: old_base.clone(),
                        base_url: old_base,
                        api_key: old_key,
                        model: self.active().model.clone(),
                        ctx_tokens: self.cfg.api.ctx_tokens,
                        curated_models: Vec::new(),
                    }),
                }
            }
            self.cfg.api.api_key = self.cfg.providers.iter().find(|p| same(&p.base_url, &f.base)).map(|p| p.api_key.clone()).unwrap_or_default();
        }
        self.cfg.api.base_url = f.base.clone();
        let cur = self.active().model.clone();
        let m = model.or_else(|| discover::pick_model(&f, &cur));
        if let Some(m) = &m {
            self.active_mut().model = m.clone();
        }
        // вікно контексту з пресета бекенда, якщо його знаємо
        if let Some((bi, b)) = self.cfg.backends.iter().enumerate().find(|(_, b)| b.api_base() == f.base) {
            let sel = self.ui.backend_preset.get(bi).copied().unwrap_or(0);
            if let Some(p) = b.presets.get(sel) {
                if p.ctx > 0 {
                    self.cfg.api.ctx_tokens = p.ctx;
                }
            }
        }
        self.models = f.models.clone();
        self.conn = Conn::Online;
        self.save_cfg();
        self.toast(lf!("Connected: {}{}", "Підключено: {}{}", f.name, m.map(|m| format!(" · {}", panels::short(&m, 32))).unwrap_or_default()));
    }

    /// Назва для статусу підключення: ім'я бекенда за адресою або хост:порт.
    pub fn server_name(&self) -> String {
        let base = self.cfg.api.base_url.trim_end_matches('/').replace("://localhost", "://127.0.0.1");
        if let Some(b) = self.cfg.backends.iter().find(|b| b.kind != config::BackendKind::App && b.api_base() == base) {
            return b.name.clone();
        }
        if let Some(f) = self.found.iter().find(|f| f.base == base) {
            return f.name.clone();
        }
        base.trim_start_matches("http://").trim_start_matches("https://").trim_end_matches("/v1").to_string()
    }

    /// Фоновий запуск дії (старт/стоп бекендів тощо) з повідомленням у тост.
    pub fn bg(&self, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
        let tx = self.action_rx.0.clone();
        std::thread::spawn(move || {
            let msg = match f() {
                Ok(m) => m,
                Err(e) => format!("⚠ {e}"),
            };
            let _ = tx.send(msg);
        });
    }

    pub fn refresh_backends(&mut self, force: bool) {
        if self.backends_rx.is_some() {
            return;
        }
        if !force && self.backends_at.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false) {
            return;
        }
        self.backends_at = Some(Instant::now());
        let list = self.cfg.backends.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::backends::probe_all(&list));
        });
        self.backends_rx = Some(rx);
    }

    fn poll_misc(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.models_rx {
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    self.models = list;
                    self.models_rx = None;
                    self.conn = Conn::Online;
                    // лише активна сесія; інші — коли до них перейдуть або запустять (fit_model)
                    let sid = self.active().id;
                    self.fit_model(sid);
                    if let Some(t) = &mut self.ui.conn_test {
                        *t = lf!("✓ connected · models: {}", "✓ з'єднання є · моделей: {}", self.models.len());
                    }
                }
                Ok(Err(e)) => {
                    self.models_rx = None;
                    self.conn = Conn::Offline(e.clone());
                    if self.cfg.ui.auto_connect && !self.auto_tried {
                        self.auto_tried = true;
                        self.discover(true);
                    }
                    if let Some(t) = &mut self.ui.conn_test {
                        *t = format!("✗ {e}");
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.models_rx = None,
                Err(_) => {}
            }
        }
        if let Some(rx) = &self.discover_rx {
            if let Ok(list) = rx.try_recv() {
                self.discover_rx = None;
                self.scanning = false;
                self.found = list;
                if self.auto_connect_pending {
                    self.auto_connect_pending = false;
                    if self.conn != Conn::Online && !self.found.is_empty() {
                        self.connect_to(0, None);
                    }
                }
            }
        }
        if let Some(rx) = &self.backends_rx {
            if let Ok(list) = rx.try_recv() {
                self.backends = list;
                self.backends_rx = None;
            }
        }
        if let Some(rx) = &self.git_rx {
            match rx.try_recv() {
                Ok(g) => {
                    self.git = g;
                    self.git_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.git_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        while let Ok(msg) = self.action_rx.1.try_recv() {
            self.event(EvKind::Info, msg.clone());
            self.toast(msg);
            self.backends_at = None;
        }
        if self.mcp_at.elapsed() > Duration::from_secs(2) {
            if let Ok(p) = self.mcp.try_lock() {
                self.mcp_status = p.status(&self.cfg.mcp_servers);
                self.mcp_at = Instant::now();
            }
        }
        self.poll_orchestra(ctx);
    }

    fn poll_orchestra(&mut self, ctx: &egui::Context) {
        use crate::orchestra::OrchEvent;
        let Some(rx) = self.orch.rx.take() else { return };
        let mut disconnected = false;
        let mut toast_msg: Option<String> = None;
        let mut auto_start = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => match ev {
                    OrchEvent::Status(s) => self.orch.status = s,
                    OrchEvent::PlanReady(plan) => {
                        self.orch.states.clear();
                        self.orch.logs.clear();
                        for t in &plan.tasks {
                            self.orch.states.insert(
                                t.id.clone(),
                                (crate::orchestra::OrchTaskStatus::Pending, String::new(), String::new()),
                            );
                        }
                        self.orch.plan = Some(plan);
                        self.orch.planning = false;
                        self.orch.status = l!("Plan ready", "План готовий").into();
                        toast_msg = Some(l!("🎼 Orchestra DAG plan is ready", "🎼 План DAG оркестратора готовий").into());
                        if self.orch.auto_run_after_plan {
                            self.orch.auto_run_after_plan = false;
                            auto_start = true;
                        }
                    }
                    OrchEvent::TaskState { id, status, worker, detail } => {
                        self.orch.states.insert(id, (status, worker, detail));
                    }
                    OrchEvent::WorkerLog { id, line } => {
                        let entry = self.orch.logs.entry(id).or_default();
                        if entry.len() >= 200 {
                            entry.remove(0);
                        }
                        entry.push(line);
                    }
                    OrchEvent::Summary(s) => {
                        self.orch.summary = Some(s);
                    }
                    OrchEvent::Error(e) => {
                        self.orch.error = Some(e.clone());
                        self.orch.planning = false;
                        self.orch.running = false;
                        self.orch.auto_run_after_plan = false;
                        self.orch.status = l!("Error", "Помилка").into();
                    }
                    OrchEvent::Finished { ok, cancelled } => {
                        self.orch.running = false;
                        self.orch.planning = false;
                        self.orch.auto_run_after_plan = false;
                        self.orch.status = if cancelled {
                            l!("Cancelled", "Скасовано").into()
                        } else if ok {
                            l!("Completed", "Завершено").into()
                        } else {
                            l!("Finished with errors", "Завершено з помилками").into()
                        };
                        toast_msg = Some(if cancelled {
                            l!("⏹ Orchestra stopped", "⏹ Оркестратор зупинено").into()
                        } else if ok {
                            l!("✓ Orchestra run completed", "✓ Оркестратор успішно завершив роботу").into()
                        } else {
                            l!("⚠ Orchestra finished with failures", "⚠ Оркестратор завершив із помилками").into()
                        });
                    }
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.orch.planning = false;
            self.orch.running = false;
            self.orch.auto_run_after_plan = false;
        } else {
            self.orch.rx = Some(rx);
        }
        if let Some(msg) = toast_msg {
            self.toast(msg);
        }
        if auto_start {
            orchestra_ui::start_execute(self, ctx);
        }
    }

    pub fn do_action(&mut self, a: Action, ctx: &egui::Context) {
        match a {
            Action::Send(t) => {
                self.input = t;
                self.submit(ctx);
            }
            Action::SetInput(t) => {
                self.input = t;
                self.ui.focus_input = true;
            }
            Action::Retry => self.retry(ctx),
            // редагування прибирає й зміни файлів після повідомлення — якщо вони є, спершу підтвердження
            Action::EditFrom(i) if self.rewind_file_count(i) > 0 => self.ui.confirm_rewind = Some(i),
            Action::EditFrom(i) => {
                self.edit_from(i);
            }
            Action::Rewind(i) => self.ui.confirm_rewind = Some(i),
            Action::Copy(t) => {
                ctx.copy_text(t);
                self.toast(l!("Copied", "Скопійовано"));
            }
            Action::OpenSettings => self.ui.settings = true,
            Action::OpenConnect => {
                self.ui.connect = true;
                self.discover(false);
            }
            Action::OpenContext => self.ui.context_modal = true,
            Action::MaskToolOutputs => {
                let n = agent::mask_tool_outputs_now(&mut self.active_mut().history, 6);
                self.save_active();
                self.toast(lf!("Masked {n} old tool outputs", "Замасковано {n} старих виводів тулів"));
            }
            Action::CompactNow => self.start(Job::Compact, ctx),
            Action::ShowMore => self.ui.show_n += 80,
            Action::PickFolder => self.pick_folder(),
            Action::ExecutePlan => self.execute_plan(ctx),
            Action::Unqueue(i) => {
                if i < self.queue.len() {
                    self.queue.remove(i);
                }
            }
            Action::Stop => self.stop(),
            Action::ForkSession => self.fork_session(),
            Action::OpenDiff(path) => self.open_diff(path),
        }
    }

    pub fn add_plan_item(&mut self, text: String) {
        let s = self.active_mut();
        s.todos.push(Todo { text: text.clone(), status: agent::TodoStatus::Pending });
        self.save_active();
        self.event(EvKind::Plan, lf!("added to plan: {text}", "додано в план: {text}"));
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        // відкрите меню/випадний список закривається своїм Esc — не зупиняємо агента
        let popup = ctx.memory(|m| m.any_popup_open());
        let (esc, k, t, enter_ctrl, comma, f) = ctx.input_mut(|i| {
            (
                !popup && i.consume_key(Modifiers::NONE, Key::Escape),
                i.consume_key(Modifiers::COMMAND, Key::K),
                i.consume_key(Modifiers::COMMAND, Key::T),
                i.consume_key(Modifiers::COMMAND, Key::Enter),
                i.consume_key(Modifiers::COMMAND, Key::Comma),
                i.consume_key(Modifiers::COMMAND, Key::F),
            )
        });
        if esc {
            if self.ask.is_some() {
                if let Some((_, _, tx)) = self.ask.take() {
                    let _ = tx.send(Approval::No);
                }
            } else if self.ui.palette || self.ui.settings || self.ui.complex || self.ui.confirm_delete.is_some() || self.ui.confirm_start.is_some() || self.ui.confirm_rewind.is_some() || self.ui.rename.is_some() || self.ui.connect || self.ui.models || self.ui.context_modal || self.ui.orchestra || self.ui.diff_modal.is_some() {
                self.ui.models = false;
                self.ui.context_modal = false;
                self.ui.orchestra = false;
                self.ui.diff_modal = None;
                self.ui.confirm_rewind = None;
                self.ui.connect = false;
                self.ui.palette = false;
                self.ui.settings = false;
                self.ui.complex = false;
                self.ui.confirm_delete = None;
                self.ui.confirm_start = None;
                self.ui.rename = None;
            } else if self.ui.chat_search {
                self.ui.chat_search = false;
                self.ui.chat_search_q.clear();
            } else if self.is_running() {
                self.stop();
            }
        }
        if k {
            self.ui.palette = !self.ui.palette;
            self.ui.palette_q.clear();
            self.ui.palette_sel = 0;
        }
        if t {
            self.new_session();
        }
        if comma {
            self.ui.settings = true;
        }
        if f {
            self.ui.chat_search = !self.ui.chat_search;
            if self.ui.chat_search {
                self.ui.chat_search_focus = true;
            } else {
                self.ui.chat_search_q.clear();
            }
        }
        if enter_ctrl && !self.is_running() {
            self.ui.autonomous = !self.ui.autonomous;
            self.toast(if self.ui.autonomous { l!("Autonomous: on — plan first, then execution", "Автономно: увімкнено — спершу план, потім виконання") } else { l!("Autonomous: off", "Автономно: вимкнено") });
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let t = match &self.run {
            Some(r) => format!("⏳ {} — Damask Harness", self.cfg.sessions.iter().find(|s| s.id == r.session_id).map(|s| s.name.as_str()).unwrap_or("")),
            None => format!("{} — Damask Harness", self.active().name),
        };
        if t != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(t.clone()));
            self.title = t;
        }
    }
}

/// Потік агента.
#[allow(clippy::too_many_arguments)]
fn worker(cfg: Config, s: config::Session, project: ProjectInfo, pool: Arc<Mutex<McpPool>>, cancel: Arc<AtomicBool>, tx: mpsc::Sender<AgentEvent>, ctx: egui::Context, job: Job) {
    let send = |e: AgentEvent| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    if cfg.mcp_servers.iter().any(|m| m.enabled) {
        send(AgentEvent::Status(l!("MCP: connecting…", "MCP: підключення…").into()));
    }
    let has_mcp = match pool.lock() {
        Ok(mut p) => {
            p.sync(&cfg.mcp_servers);
            !p.defs().is_empty()
        }
        Err(_) => false,
    };
    let mut history = s.history.clone();
    // системний промпт оновлюється, але саммарі попередньої компактації зберігається
    let sys = agent::system_prompt(&cfg, &project, has_mcp);
    const MARK: &str = agent::SUMMARY_MARK;
    match history.first_mut() {
        Some(m) if m.role == "system" => {
            let old = m.content.as_text();
            let summary = old.find(MARK).map(|i| old[i..].to_string()).unwrap_or_default();
            let new = format!("{sys}{summary}");
            if new != old {
                m.content = new.into();
            }
        }
        _ => history.insert(0, Message::system(&sys)),
    }
    let target = openai::ChatTarget { api: &cfg.api, model: &s.model, thinking: s.thinking };
    let chat = |m: &[Message], tools: Option<&[openai::ToolDef]>, on: &mut dyn FnMut(openai::StreamEvent)| openai::stream_chat(&target, m, tools, &cancel, on);
    let mut on = |e: AgentEvent| send(e);
    let mut a = agent::Agent::new(&cfg, s.cwd_path(), &chat, &cancel, &mut on);
    a.mcp = Some(&pool);
    a.checkpoints = Some(checkpoint::session_dir(s.id));
    a.todos = s.todos.clone();
    a.hooks = project.hooks.clone();
    let res = match job {
        Job::Turn { text, images } => a.run_turn(&mut history, &text, &images, false).map(|_| ()),
        Job::Complex { task, images, minutes, rounds } => {
            let deadline = minutes.filter(|m| *m > 0.0).map(|m| Duration::from_secs((m * 60.0) as u64));
            a.run_complex(&mut history, &task, &images, deadline, rounds)
        }
        Job::Plan { text, images } => a.run_plan(&mut history, &text, &images),
        Job::Compact => a.force_compact(&mut history),
    };
    let todos = a.todos.clone();
    drop(a);
    if let Err(e) = res {
        send(AgentEvent::Error(e));
    }
    send(AgentEvent::HistorySync { history, todos });
    send(AgentEvent::Finished { cancelled: cancel.load(Ordering::Relaxed) });
}

/// Службовий блок етапу планування в тексті запиту (див. agent::run_plan).
const PLANNING_MARK: &str = "\n\n[Planning mode]";
const AUTONOMOUS_MARK: &str = "\n\n[Autonomous mode]";

/// У якому режимі повторити запит.
#[derive(Debug, PartialEq)]
enum RetryKind {
    Turn,
    Plan,
    Complex,
}

/// Текст для повтору й режим: прикріплені @файли й команда лишаються, службові блоки режимів і плану — ні.
fn retry_request(raw: &str) -> (String, RetryKind) {
    let kind = if raw.contains(PLANNING_MARK) {
        RetryKind::Plan
    } else if raw.contains(AUTONOMOUS_MARK) {
        RetryKind::Complex
    } else {
        RetryKind::Turn
    };
    let cut = [PLANNING_MARK, AUTONOMOUS_MARK, agent::PLAN_MARK].iter().filter_map(|m| raw.find(m)).min().unwrap_or(raw.len());
    (raw[..cut].to_string(), kind)
}

/// Зберегти data-URL зображення у файл `dir/retry-<n>.<ext>` (для повтору запиту з тими ж зображеннями).
pub(super) fn data_url_to_file(url: &str, dir: &std::path::Path, n: usize) -> Option<String> {
    let (head, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
    let ext = match head {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        _ => return None,
    };
    let bytes = b64_decode(data)?;
    std::fs::create_dir_all(dir).ok()?;
    let p = dir.join(format!("retry-{n}.{ext}"));
    std::fs::write(&p, bytes).ok()?;
    Some(p.to_string_lossy().to_string())
}

/// Стандартний base64 (з `=` у кінці або без).
fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let s = s.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut acc = 0u32;
        for (k, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * k);
        }
        let bytes = [(acc >> 16) as u8, (acc >> 8) as u8, acc as u8];
        out.extend_from_slice(&bytes[..chunk.len() - 1]);
    }
    Some(out)
}

/// «/шлях/до/файлу …» — звичайний текст, а не slash-команда.
fn looks_like_path(name: &str) -> bool {
    name[1..].contains('/') || name.contains('\\')
}

/// Name of a fresh session in the current language.
pub fn new_session_name() -> &'static str {
    l!("New session", "Нова сесія")
}

/// A session still carrying a default name (any language): the first request renames it.
impl DamaskApp {
    fn step_snap_qa(&mut self, ctx: &egui::Context) {
        let Some(qa) = self.snap_qa.as_mut() else {
            return;
        };
        let shots: Vec<Arc<egui::ColorImage>> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(Arc::clone(image)),
                    _ => None,
                })
                .collect()
        });
        if let Some(image) = shots.into_iter().last() {
            let name = match qa.stage {
                0 => "main.png",
                1 => "connect.png",
                2 => "connect_cloud.png",
                3 => "settings.png",
                4 => "settings_connection.png",
                5 => "orchestra_mission.png",
                6 => "orchestra_team.png",
                _ => "extra.png",
            };
            let _ = std::fs::create_dir_all(&qa.dir);
            if let Some(rgba) = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, image.as_raw().to_vec()) {
                let _ = rgba.save(qa.dir.join(name));
            }
            qa.waiting = false;
            qa.stage = qa.stage.saturating_add(1);
            qa.frames = 0;
        }
        if qa.waiting {
            ctx.request_repaint();
            return;
        }
        match qa.stage {
            0 => {
                self.ui.settings = false;
                self.ui.complex = false;
                self.ui.palette = false;
                self.ui.connect = false;
                self.ui.models = false;
                self.ui.context_modal = false;
                self.ui.orchestra = false;
                self.ui.diff_modal = None;
                self.cfg.show_right = true;
                self.ui.tab = Tab::Plan;
            }
            1 => {
                self.ui.connect = true;
                self.ui.connect_tab = 0;
            }
            2 => {
                self.ui.connect = true;
                self.ui.connect_tab = 1;
            }
            3 => {
                self.ui.connect = false;
                self.ui.settings = true;
                self.ui.settings_page = 0;
            }
            4 => {
                self.ui.settings = true;
                self.ui.settings_page = 1;
                self.ui.prov_form_open = true;
            }
            5 => {
                self.ui.prov_form_open = false;
                self.ui.settings = false;
                self.ui.orchestra = true;
                self.orch.view_tab = 0;
            }
            6 => {
                self.ui.orchestra = true;
                self.orch.view_tab = 1;
            }
            _ => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        if qa.frames >= 6 {
            qa.waiting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        } else {
            qa.frames += 1;
        }
        ctx.request_repaint();
    }
}

pub fn is_untitled(name: &str) -> bool {
    matches!(name, "New session" | "Нова сесія" | "Робоче") || name.starts_with("Сесія ") || name.starts_with("Session ")
}

impl eframe::App for DamaskApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if (ctx.zoom_factor() - self.cfg.ui.scale).abs() > 0.001 {
            ctx.set_zoom_factor(self.cfg.ui.scale);
        }
        self.poll_run(ctx);
        self.poll_misc(ctx);
        if self.conn == Conn::Online && self.run.is_none() {
            if let Some(t) = self.pending_send.take() {
                // тестовий хук: «a ||| b ||| c» — перший запит іде одразу, решта стає в чергу
                for part in t.split("|||").map(str::trim).filter(|p| !p.is_empty()) {
                    self.input = part.to_string();
                    self.submit(ctx);
                }
            } else if std::env::var_os("MK_AUTOEXEC").is_some() && self.can_execute_plan() && !self.plan_task.is_empty() && !self.active().todos.iter().any(|t| t.status == agent::TodoStatus::Done) {
                self.execute_plan(ctx);
            }
        }
        self.shortcuts(ctx);
        self.update_title(ctx);
        let system_open = self.cfg.show_right && self.ui.tab == Tab::System;
        self.monitor.detailed.store(system_open, Ordering::Relaxed);
        if system_open {
            self.refresh_backends(false);
            ctx.request_repaint_after(Duration::from_secs(3));
        }
        if self.run.is_some() || self.orch.running || self.orch.planning {
            // таймер і спінер — 8 кадрів/с замість безперервного рендеру
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if let Some((_, t)) = &self.toast {
            if t.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }

        let mut actions: Vec<Action> = Vec::new();
        let sid_now = self.active().id;
        if self.ui.last_active != sid_now {
            self.ui.last_active = sid_now;
            self.ui.confirm_rewind = None;
            self.ui.plan_edit = None;
        }
        // адаптивність: на вузькому вікні (або коли відкрита права панель і місця мало)
        // сайдбар ховається за кнопкою ☰, щоб чат не стискався до нечитабельного
        let width = ctx.screen_rect().width();
        self.ui.compact = width < 900.0 || (self.cfg.show_right && width < 1180.0);
        if !self.ui.compact {
            self.ui.side_open = false;
        }
        panels::top_bar(self, ctx);
        panels::status_bar(self, ctx);
        if self.sidebar_visible() {
            panels::sidebar(self, ctx);
        }
        if self.cfg.show_right && !(self.ui.side_open && width < 760.0) {
            panels::right_panel(self, ctx);
        }
        panels::composer(self, ctx, &mut actions);
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG))
            .show(ctx, |ui| chat::show(self, ui, &mut actions));
        dialogs::show_all(self, ctx);
        for a in actions {
            self.do_action(a, ctx);
        }
        self.step_snap_qa(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let running = self.run.is_some();
        self.orch.cancel.store(true, Ordering::Relaxed);
        self.stop();
        if running {
            // дати воркеру мить, щоб вбити дерево bash-процесів (збірки, сервери)
            std::thread::sleep(Duration::from_millis(400));
        }
        for s in &self.cfg.sessions {
            let _ = config::save_session(s);
        }
        let _ = self.cfg.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_keeps_the_mode_of_the_request() {
        let (t, k) = retry_request("задача\n\n[Planning mode] Do NOT implement");
        assert_eq!((t.as_str(), k), ("задача", RetryKind::Plan));
        let (t, k) = retry_request("задача\n\n[Autonomous mode] First make a plan");
        assert_eq!((t.as_str(), k), ("задача", RetryKind::Complex));
        let (t, k) = retry_request(&format!("просто{}\n- [ ] x", agent::PLAN_MARK));
        assert_eq!((t.as_str(), k), ("просто", RetryKind::Turn));
        assert_eq!(retry_request("текст").0, "текст");
    }

    #[test]
    fn retry_images_roundtrip_through_files() {
        assert_eq!(b64_decode("").unwrap(), b"");
        assert_eq!(b64_decode("Zg==").unwrap(), b"f");
        assert_eq!(b64_decode("Zm8=").unwrap(), b"fo");
        assert_eq!(b64_decode("Zm9vYmFy").unwrap(), b"foobar");
        assert!(b64_decode("Zm9v!").is_none());
        let dir = std::env::temp_dir().join("damask_retry_test");
        let p = data_url_to_file("data:image/png;base64,iVBORw0KGgo=", &dir, 0).unwrap();
        assert!(p.ends_with("retry-0.png"));
        assert_eq!(std::fs::read(&p).unwrap(), b"\x89PNG\r\n\x1a\n");
        // та сама картинка знову стає тим самим data-URL
        assert_eq!(openai::image_data_url(&p).unwrap(), "data:image/png;base64,iVBORw0KGgo=");
        assert!(data_url_to_file("data:text/plain;base64,Zg==", &dir, 1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_are_not_commands() {
        assert!(looks_like_path("/usr/bin/foo"));
        assert!(looks_like_path("/c:\\x"));
        assert!(!looks_like_path("/clear"));
        assert!(!looks_like_path("/"));
    }
}
