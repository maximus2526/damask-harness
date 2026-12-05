use crate::agent::{self, AgentEvent};
use crate::config::{Config, McpServer, ThinkingLevel};
use crate::openai::Message;
use eframe::egui;
use std::sync::mpsc;

#[derive(PartialEq)]
enum View {
    Idle,
    Running,
}

pub struct MkApp {
    cfg: Config,
    history: Vec<Message>,
    log: Vec<String>,
    input: String,
    view: View,
    rx: Option<mpsc::Receiver<AgentEvent>>,
    model_list: Vec<String>,
    models_rx: Option<mpsc::Receiver<Vec<String>>>,
    new_mcp_name: String,
    new_mcp_cmd: String,
    new_mcp_args: String,
    error: String,
}

impl MkApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        MkApp {
            cfg: Config::load(),
            history: Vec::new(),
            log: Vec::new(),
            input: String::new(),
            view: View::Idle,
            rx: None,
            model_list: Vec::new(),
            models_rx: None,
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
                                self.history.push(Message::user(&format!("🤖 {text}")));
                            }
                            AgentEvent::Done | AgentEvent::Error(_) => {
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
            if let Ok(list) = rx.try_recv() {
                self.model_list = list;
            } else {
                self.models_rx = Some(rx);
            }
        }
    }

    fn send(&mut self) {
        if self.input.trim().is_empty() || self.view == View::Running {
            return;
        }
        let text = std::mem::take(&mut self.input);
        self.history.push(Message::user(&text));
        self.cfg.save().ok();
        self.view = View::Running;
        self.error.clear();

        let cfg = self.cfg.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut hist: Vec<Message> = vec![Message::system(&agent::build_system(&cfg))];
            let res = agent::run_turn_net(&cfg, &mut hist, &text, &mut |e| {
                let _ = tx.send(e);
            });
            if let Err(e) = res {
                let _ = tx.send(AgentEvent::Error(e));
            }
        });
        self.rx = Some(rx);
    }

    fn fetch_models(&mut self) {
        let cfg = self.cfg.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let url = format!("{}/models", cfg.base_url.trim_end_matches('/'));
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
    }

    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("MK-Harness");
        ui.add_space(4.0);
        ui.label("OpenAI v1 endpoint:");
        ui.text_edit_singleline(&mut self.cfg.base_url);
        ui.label("API key (якщо треба):");
        ui.add(egui::TextEdit::singleline(&mut self.cfg.api_key).password(true));
        ui.horizontal(|ui| {
            ui.label("Модель:");
            egui::ComboBox::from_id_salt("model_combo")
                .selected_text(self.cfg.model.clone())
                .show_ui(ui, |ui| {
                    for m in &self.model_list {
                        ui.selectable_value(&mut self.cfg.model, m.clone(), m);
                    }
                });
            if ui.button("Оновити").clicked() {
                self.fetch_models();
            }
        });
        ui.text_edit_singleline(&mut self.cfg.model);
        ui.label("Рівень мислення:");
        egui::ComboBox::from_id_salt("think_combo")
            .selected_text(self.cfg.thinking.label())
            .show_ui(ui, |ui| {
                for lv in ThinkingLevel::all() {
                    ui.selectable_value(&mut self.cfg.thinking, lv, lv.label());
                }
            });
        ui.horizontal(|ui| {
            ui.label("Ліміт кроків агента:");
            ui.add(egui::DragValue::new(&mut self.cfg.max_steps).range(1..=100));
        });
        ui.separator();
        ui.strong("MCP-сервери (stdio):");
        for (i, srv) in self.cfg.mcp_servers.clone().into_iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{} — {} {}", srv.name, srv.command, srv.args.join(" ")));
                if ui.small_button("×").clicked() {
                    self.cfg.mcp_servers.remove(i);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_mcp_name).desired_width(60.0).hint_text("ім'я"));
            ui.add(egui::TextEdit::singleline(&mut self.new_mcp_cmd).desired_width(120.0).hint_text("команда"));
            ui.add(egui::TextEdit::singleline(&mut self.new_mcp_args).desired_width(80.0).hint_text("аргументи"));
            if ui.button("+").clicked() && !self.new_mcp_name.is_empty() && !self.new_mcp_cmd.is_empty() {
                self.cfg.mcp_servers.push(McpServer {
                    name: std::mem::take(&mut self.new_mcp_name),
                    command: std::mem::take(&mut self.new_mcp_cmd),
                    args: std::mem::take(&mut self.new_mcp_args)
                        .split_whitespace()
                        .map(String::from)
                        .collect(),
                });
            }
        });
        if ui.button("Зберегти налаштування").clicked() {
            self.cfg.save().ok();
            self.log.push("✓ налаштування збережено".into());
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
}

impl eframe::App for MkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        if self.view == View::Running {
            ctx.request_repaint();
        }
        egui::SidePanel::left("settings").resizable(true).default_width(320.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.settings_panel(ui));
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::TopBottomPanel::bottom("input").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::multiline(&mut self.input)
                            .desired_rows(2)
                            .hint_text("Запит агенту… (Enter — надіслати, Shift+Enter — новий рядок)"),
                    );
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                    if (resp.has_focus() && enter) || ui.button("Надіслати").clicked() {
                        self.send();
                    }
                });
                if self.view == View::Running {
                    ui.colored_label(egui::Color32::GRAY, "агент працює…");
                }
                if !self.error.is_empty() {
                    ui.colored_label(egui::Color32::RED, &self.error);
                }
            });
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                for m in self.history.clone() {
                    let prefix = if m.role == "user" && m.content.starts_with("🤖") { "" } else { "👤 " };
                    ui.label(format!("{prefix}{}", m.content));
                    ui.separator();
                }
                for l in self.log.clone() {
                    ui.colored_label(egui::Color32::DARK_GRAY, l);
                }
            });
        });
    }
}
