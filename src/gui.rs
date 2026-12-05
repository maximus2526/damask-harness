//! GUI v2: сесії, медіа, «Комплексна робота», налаштування окремо.
use crate::agent::{self, AgentEvent};
use crate::config::{Config, McpServer, ThinkingLevel};
use crate::openai::Message;
use eframe::egui;
use std::sync::mpsc;
use std::time::Duration;

#[derive(PartialEq)]
enum View {
    Idle,
    Running,
    /// Виконується «Комплексна робота».
    Complex,
}

pub struct MkApp {
    cfg: Config,
    /// Екранна історія (показові повідомлення поточної сесії).
    history: Vec<Message>,
    log: Vec<String>,
    input: String,
    /// Живий стрімінг-буфер поточної відповіді.
    live: String,
    /// Шляхи прикріплених медіафайлів (до наступного send).
    attach: Vec<String>,
    view: View,
    rx: Option<mpsc::Receiver<AgentEvent>>,
    model_list: Vec<String>,
    models_rx: Option<mpsc::Receiver<Vec<String>>>,
    /// Результат огляду MCP-тулів (імена для логу).
    mcp_rx: Option<mpsc::Receiver<Vec<String>>>,
    /// Поле «хвилин» для комплексної роботи (порожньо — без ліміту).
    complex_minutes: String,
    show_settings: bool,
    new_session_name: String,
    new_mcp_name: String,
    new_mcp_cmd: String,
    new_mcp_args: String,
    error: String,
}

impl MkApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let cfg = Config::load();
        let history = cfg
            .active_session()
            .map(|s| s.history.clone())
            .unwrap_or_default();
        MkApp {
            cfg,
            history,
            log: Vec::new(),
            input: String::new(),
            live: String::new(),
            attach: Vec::new(),
            view: View::Idle,
            rx: None,
            model_list: Vec::new(),
            models_rx: None,
            mcp_rx: None,
            complex_minutes: String::new(),
            show_settings: false,
            new_session_name: String::new(),
            new_mcp_name: String::new(),
            new_mcp_cmd: String::new(),
            new_mcp_args: String::new(),
            error: String::new(),
        }
    }

    fn poll_worker(&mut self) {
        if let Some(rx) = self.rx.take() {
            let mut keep = false;
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        match ev {
                            AgentEvent::Status(s) => self.log.push(format!("⚙ {s}")),
                            AgentEvent::ToolStart(name, args) => {
                                self.log.push(format!("▶ тул {name}: {}", short(&args, 120)))
                            }
                            AgentEvent::ToolDone(name, out) => {
                                self.log.push(format!("✓ {name}: {}", short(&out, 300)))
                            }
                            AgentEvent::Assistant(text) => {
                                self.live.clear();
                                self.history.push(Message::user(&format!("🤖 {text}")));
                            }
                            AgentEvent::Delta(d) => {
                                self.live.push_str(&d);
                            }
                            AgentEvent::Compacted(n) => {
                                self.log.push(format!("🗜 стиснено контекст: {n} повідомл."))
                            }
                            AgentEvent::Progress(s) => self.log.push(format!("⏳ {s}")),
                            AgentEvent::HistorySync(h) => {
                                if let Some(s) = self.cfg.active_session_mut() {
                                    s.history = h;
                                    self.cfg.save().ok();
                                }
                                keep = true;
                            }
                            AgentEvent::Done | AgentEvent::ComplexDone | AgentEvent::Error(_) => {
                                self.live.clear();
                                if let AgentEvent::Error(e) = ev {
                                    self.error = e;
                                }
                                keep = false;
                            }
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        keep = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            if keep {
                self.rx = Some(rx);
            } else {
                self.view = View::Idle;
            }
        }
        if let Some(rx) = self.models_rx.take() {
            match rx.try_recv() {
                Ok(list) => self.model_list = list,
                Err(mpsc::TryRecvError::Empty) => self.models_rx = Some(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        if let Some(rx) = self.mcp_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
                    for l in lines {
                        self.log.push(format!("🔌 {l}"));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => self.mcp_rx = Some(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
    }    /// Запустити worker-потік: Some(mins) — «Комплексна робота» з бюджетом.
    fn start_worker(&mut self, text: String, minutes: Option<f64>) {
        if text.trim().is_empty() || self.view != View::Idle {
            return;
        }
        let images = std::mem::take(&mut self.attach);
        let note = if images.is_empty() {
            String::new()
        } else {
            format!(" 📎 {}: {}", images.len(), images.join(", "))
        };
        self.history.push(Message::user(&format!("{text}{note}")));
        let cfg = self.cfg.clone();
        let (tx, rx) = mpsc::channel();
        self.view = if minutes.is_some() { View::Complex } else { View::Running };
        self.error.clear();
        std::thread::spawn(move || {
            let api = cfg.api.clone();
            let (model, thinking) = cfg
                .active_session()
                .map(|s| (s.model.clone(), s.thinking))
                .unwrap_or_else(|| (String::new(), ThinkingLevel::Medium));
            let target = crate::openai::ChatTarget { api: &api, model: &model, thinking };
            // історія сесії + системний промпт на початку
            let mut hist: Vec<Message> = cfg
                .active_session()
                .map(|s| s.history.clone())
                .unwrap_or_default();
            if hist.first().map(|m| m.role == "system").unwrap_or(true) {
                hist.insert(0, Message::system(&agent::build_system(&cfg)));
            }
            let deadline = minutes
                .filter(|m| *m > 0.0)
                .map(|m| Duration::from_secs((m * 60.0) as u64));
            let mut on = |e: AgentEvent| {
                let _ = tx.send(e);
            };
            // wrapper: кожен delta-шматок летить у головний канал живо (стрімінг у GUI)
            let tx2 = tx.clone();
            let chat = move |
                t: &crate::openai::ChatTarget,
                m: &[crate::openai::Message],
                tools: Option<Vec<crate::openai::ToolDef>>,
            | -> Result<(String, Vec<crate::openai::ToolCall>), String> {
                let tx3 = tx2.clone();
                crate::openai::stream_chat(
                    t,
                    m,
                    tools,
                    Some(&mut move |d: String| {
                        let _ = tx3.send(AgentEvent::Delta(d));
                    }),
                )
            };
            let res = match minutes {
                Some(_) => agent::run_complex(
                    &target, &cfg, &mut hist, &text, &images, deadline,
                    &chat, &mut on,
                ),
                None => agent::run_turn(
                    &target, &cfg, &mut hist, &text, &images, &chat, &mut on,
                ),
            };
            let _ = tx.send(AgentEvent::HistorySync(hist));
            if let Err(e) = res {
                let _ = tx.send(AgentEvent::Error(e));
            }
        });
        self.rx = Some(rx);
    }

    fn send(&mut self) {
        let text = std::mem::take(&mut self.input);
        self.start_worker(text, None);
    }

    fn send_complex(&mut self) {
        let text = std::mem::take(&mut self.input);
        let minutes = self.complex_minutes.trim().parse::<f64>().ok().filter(|m| *m > 0.0);
        self.start_worker(text, minutes);
    }

    fn attach_files(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("Зображення", &["png", "jpg", "jpeg", "gif", "webp", "bmp"])
            .pick_files()
        {
            for f in files {
                if let Some(p) = f.to_str() {
                    self.attach.push(p.to_string());
                }
            }
        }
    }

    fn switch_session(&mut self, idx: usize) {
        self.cfg.active = idx.min(self.cfg.sessions.len().saturating_sub(1));
        self.history = self
            .cfg
            .active_session()
            .map(|s| s.history.clone())
            .unwrap_or_default();
        self.log.clear();
        self.error.clear();
        self.cfg.save().ok();
    }

    /// Огляд MCP-тулів: запустити увімкнені сервери й показати їхні тули в журналі.
    fn list_mcp_tools(&mut self) {
        let cfg = self.cfg.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            for srv in cfg.mcp_servers.iter().filter(|s| s.enabled) {
                match crate::mcp::McpConnection::spawn(srv) {
                    Ok(mut conn) => {
                        let prefix = format!("{}__", srv.name);
                        match conn.list_tools(&prefix) {
                            Ok(tools) => out.push(format!(
                                "'{}': {} тулів — {}",
                                srv.name,
                                tools.len(),
                                tools.iter().map(|(p, _, _)| p.as_str()).collect::<Vec<_>>().join(", ")
                            )),
                            Err(e) => out.push(format!("'{}': помилка tools/list: {e}", srv.name)),
                        }
                    }
                    Err(e) => out.push(format!("'{}': не запустився — {e}", srv.name)),
                }
            }
            if out.is_empty() {
                out.push("немає увімкнених MCP-серверів".into());
            }
            let _ = tx.send(out);
        });
        self.mcp_rx = Some(rx);
    }

    fn fetch_models(&mut self) {
        let cfg = self.cfg.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let url = format!("{}/models", cfg.api.base_url.trim_end_matches('/'));
            let list = ureq::get(&url)
                .call()
                .ok()
                .and_then(|r| r.into_string().ok())
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .map(|v| {
                    v.get("data")
                        .and_then(|d| d.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(String::from))
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let _ = tx.send(list);
        });
        self.models_rx = Some(rx);
    }    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("Налаштування");
        ui.separator();
        ui.label("OpenAI v1 endpoint:");
        ui.text_edit_singleline(&mut self.cfg.api.base_url);
        ui.label("API key (якщо треба):");
        ui.add(egui::TextEdit::singleline(&mut self.cfg.api.api_key).password(true));
        ui.horizontal(|ui| {
            ui.label("Ліміт кроків агента:");
            ui.add(egui::DragValue::new(&mut self.cfg.max_steps).range(1..=100));
        });
        ui.separator();
        ui.strong("MCP-сервери (stdio):");
        let mut remove: Option<usize> = None;
        for (i, srv) in self.cfg.mcp_servers.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let changed = ui.checkbox(&mut srv.enabled, &srv.name);
                ui.label(short(&format!("{} {}", srv.command, srv.args.join(" ")), 40));
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
                let _ = changed;
            });
        }
        if let Some(i) = remove {
            self.cfg.mcp_servers.remove(i);
        }
        if ui.button("🔌 Показати MCP-тули").clicked() {
            self.list_mcp_tools();
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_mcp_name).desired_width(55.0).hint_text("ім'я"));
            ui.add(egui::TextEdit::singleline(&mut self.new_mcp_cmd).desired_width(100.0).hint_text("команда"));
            ui.add(egui::TextEdit::singleline(&mut self.new_mcp_args).desired_width(60.0).hint_text("аргументи"));
            if ui.button("+").clicked()
                && !self.new_mcp_name.is_empty()
                && !self.new_mcp_cmd.is_empty()
            {
                self.cfg.mcp_servers.push(McpServer {
                    name: std::mem::take(&mut self.new_mcp_name),
                    command: std::mem::take(&mut self.new_mcp_cmd),
                    args: std::mem::take(&mut self.new_mcp_args)
                        .split_whitespace()
                        .map(String::from)
                        .collect(),
                    enabled: true,
                });
            }
        });
        if ui.button("Зберегти").clicked() {
            self.cfg.save().ok();
            self.log.push("✓ налаштування збережено".into());
        }
    }

    /// Ліва панель: сесії + керування ними.
    fn sessions_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("Сесії");
        let mut switch_to: Option<usize> = None;
        for (i, s) in self.cfg.sessions.clone().into_iter().enumerate() {
            let label = if i == self.cfg.active {
                format!("● {}", s.name)
            } else {
                format!("  {}", s.name)
            };
            if ui.selectable_label(i == self.cfg.active, label).clicked() {
                switch_to = Some(i);
            }
        }
        if let Some(i) = switch_to {
            self.switch_session(i);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_session_name)
                    .desired_width(90.0)
                    .hint_text("ім'я сесії"),
            );
            if ui.button("+").clicked() && !self.new_session_name.trim().is_empty() {
                let name = std::mem::take(&mut self.new_session_name);
                self.cfg.add_session(name.trim(), "local-model");
                self.switch_session(self.cfg.sessions.len() - 1);
            }
        });
        if self.cfg.sessions.len() > 1 {
            if ui.small_button("Видалити поточну сесію").clicked() {
                let i = self.cfg.active;
                self.cfg.remove_session(i);
                self.switch_session(i.min(self.cfg.sessions.len() - 1));
            }
        }
        ui.separator();
        if ui.button(if self.show_settings { "⚙ Сховати налаштування" } else { "⚙ Налаштування" }).clicked() {
            self.show_settings = !self.show_settings;
        }
        if self.show_settings {
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| self.settings_panel(ui));
        }
    }

    /// Панель керування поточною сесією (модель, мислення, комплексна робота).
    fn control_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Модель:");
            let mut pick: Option<String> = None;
            let cur = self
                .cfg
                .active_session()
                .map(|s| s.model.clone())
                .unwrap_or_default();
            egui::ComboBox::from_id_salt("model_combo")
                .selected_text(short(&cur, 30))
                .show_ui(ui, |ui| {
                    for m in &self.model_list {
                        if ui.selectable_label(m == &cur, m).clicked() {
                            pick = Some(m.clone());
                        }
                    }
                    if self.model_list.is_empty() {
                        ui.label("(натисни «Оновити» або впиши вручну)");
                    }
                });
            if let Some(m) = pick {
                if let Some(s) = self.cfg.active_session_mut() {
                    s.model = m;
                }
            }
            if let Some(s) = self.cfg.active_session_mut() {
                ui.add(egui::TextEdit::singleline(&mut s.model).desired_width(140.0));
            }
            if ui.button("Оновити").clicked() {
                self.fetch_models();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Мислення:");
            egui::ComboBox::from_id_salt("think_combo")
                .selected_text(
                    self.cfg
                        .active_session()
                        .map(|s| s.thinking.label().to_string())
                        .unwrap_or_else(|| "?".into()),
                )
                .show_ui(ui, |ui| {
                    for lv in ThinkingLevel::all() {
                        let chosen = self
                            .cfg
                            .active_session()
                            .map(|s| s.thinking == lv)
                            .unwrap_or(false);
                        if ui.selectable_label(chosen, lv.label()).clicked() {
                            if let Some(s) = self.cfg.active_session_mut() {
                                s.thinking = lv;
                            }
                        }
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.view != View::Idle;
                ui.add_enabled_ui(!busy, |ui| {
                    if ui.button("🧠 Комплексна робота").clicked() {
                        self.send_complex();
                    }
                });
                ui.label("хв (порожньо — без ліміту):");
                ui.add_enabled_ui(!busy, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.complex_minutes)
                            .desired_width(40.0)
                            .hint_text("хв"),
                    );
                });
            });
        });
        if !self.attach.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Прикріплено:");
                let mut rm: Option<usize> = None;
                for (i, p) in self.attach.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(short(p, 30));
                        if ui.small_button("×").clicked() {
                            rm = Some(i);
                        }
                    });
                }
                if let Some(i) = rm {
                    self.attach.remove(i);
                }
            });
        }
    }
}

fn short(s: &str, n: usize) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() <= n {
        s
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}impl eframe::App for MkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        if self.view != View::Idle {
            ctx.request_repaint();
        }
        egui::SidePanel::left("sessions")
            .resizable(true)
            .default_width(230.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.sessions_panel(ui));
            });
        egui::TopBottomPanel::bottom("input").show(ctx, |ui| {
            if let Some(s) = self.cfg.active_session() {
                ui.colored_label(
                    egui::Color32::GRAY,
                    format!("Сесія: {} — модель {}", s.name, short(&s.model, 40)),
                );
            }
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::multiline(&mut self.input)
                        .desired_rows(3)
                        .hint_text("Запит агенту… (Enter — надіслати, Shift+Enter — новий рядок)"),
                );
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                if (resp.has_focus() && enter) || ui.button("Надіслати").clicked() {
                    self.send();
                }
            });
            ui.horizontal(|ui| {
                if ui.button("📎 Медіа").clicked() {
                    self.attach_files();
                }
                match self.view {
                    View::Idle => {}
                    View::Running => {
                        ui.colored_label(egui::Color32::GRAY, "агент працює…");
                    }
                    View::Complex => {
                        ui.colored_label(egui::Color32::LIGHT_BLUE, "комплексна робота…");
                    }
                }
                if !self.error.is_empty() {
                    ui.colored_label(egui::Color32::RED, short(&self.error, 100));
                }
            });
            ui.separator();
            let st = match self.view {
                View::Idle => "⏸ очікування",
                View::Running => "▶ робота",
                View::Complex => "⚙ комплексна робота",
            };
            let sname = self.cfg.active_session().map(|s| s.name.clone()).unwrap_or_else(|| "—".into());
            ui.colored_label(
                egui::Color32::DARK_GRAY,
                format!("{st} | сесія: {sname} | історія: {} повідомл.", self.history.len()),
            );
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            self.control_panel(ui);
            ui.separator();
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                for m in self.history.clone() {
                    if m.role == "system" {
                        continue;
                    }
                    let txt = m.content.as_text();
                    let imgs = m.content.image_count();
                    let prefix = if m.role == "user" && txt.starts_with("🤖") { "" } else { "👤 " };
                    let extra = if imgs > 0 { format!("  [🖼 {imgs}]") } else { String::new() };
                    ui.label(format!("{prefix}{txt}{extra}"));
                    ui.separator();
                }
                for l in self.log.clone() {
                    ui.colored_label(egui::Color32::DARK_GRAY, l);
                }
                if !self.live.is_empty() {
                    ui.add_space(4.0);
                    ui.colored_label(egui::Color32::LIGHT_GRAY, format!("✍ {}▌", self.live));
                }
            });
        });
    }
}