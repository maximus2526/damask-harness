//! Модальні вікна: налаштування, автономна робота, доступ, палітра, підтвердження, тост.
use super::panels::short;
use super::theme::*;
use super::{Conn, Job, DamaskApp, Tab};
use crate::agent::Approval;
use crate::config::{BackendKind, McpServer, Permission};
use eframe::egui::{self, Align, Align2, Color32, Id, Layout, Margin, Order, RichText, Sense, Stroke, Vec2};

/// Модалка для інших модулів GUI.
pub fn modal_pub(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) -> bool {
    modal(ctx, id, title, width, body)
}

/// Модалка із затемненням фону. Повертає true, якщо клікнули поза вікном або ✕.
fn modal(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut close = false;
    egui::Area::new(Id::new(id).with("bg")).order(Order::Middle).fixed_pos(egui::Pos2::ZERO).show(ctx, |ui| {
        let r = ctx.screen_rect();
        if ui.allocate_rect(r, Sense::click()).clicked() {
            close = true;
        }
        ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(150));
    });
    egui::Area::new(Id::new(id)).order(Order::Foreground).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        egui::Frame::none()
            .fill(SIDE)
            .stroke(Stroke::new(1.0, LINE))
            .rounding(16.0)
            .inner_margin(Margin::same(18.0))
            .shadow(ctx.style().visuals.window_shadow)
            .show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(bold(title, 15.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon(ui, "✕", l!("Close (Esc)", "Закрити (Esc)")).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                body(ui);
            });
    });
    close
}

pub fn show_all(app: &mut DamaskApp, ctx: &egui::Context) {
    if app.ui.models {
        super::model_manager::show(app, ctx);
    }
    if app.ui.settings {
        settings(app, ctx);
    }
    if app.ui.complex {
        complex(app, ctx);
    }
    if app.ui.connect {
        connect(app, ctx);
    }
    if app.ask.is_some() {
        ask(app, ctx);
    }
    if app.ui.palette {
        palette(app, ctx);
    }
    if let Some(i) = app.ui.confirm_delete {
        let name = app.cfg.sessions.get(i).map(|s| s.name.clone()).unwrap_or_default();
        let mut close = false;
        let mut yes = false;
        close |= modal(ctx, "confirm_del", l!("Delete session?", "Видалити сесію?"), 360.0, |ui| {
            ui.label(lf!("Session “{name}” and its history will be deleted permanently.", "Сесію «{name}» і її історію буде видалено назавжди."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if paint_btn(ui, RichText::new(l!("🗑 Delete", "🗑 Видалити")).size(12.5), RED, Some(CARD2), HOVER2, Stroke::new(1.0, LINE), 8.0, 0.0).clicked() {
                    yes = true;
                }
                if chip(ui, l!("Cancel", "Скасувати"), false).clicked() {
                    close = true;
                }
            });
        });
        if yes {
            app.delete_session(i);
            close = true;
        }
        if close {
            app.ui.confirm_delete = None;
        }
    }
    if let Some(i) = app.ui.confirm_rewind {
        let n = app.rewind_file_count(i);
        let mut close = false;
        let mut yes = false;
        close |= modal(ctx, "confirm_rewind", l!("Rewind to this message?", "Відкотити до цього повідомлення?"), 420.0, |ui| {
            if n > 0 {
                ui.label(lf!("Files the agent changed after it will be restored to their previous state ({n}).", "Файли, які агент змінив після нього, повернуться до попереднього стану ({n})."));
            } else {
                ui.label(l!("The agent did not change any files after this message (write/edit).", "Агент не змінював файлів після цього повідомлення (write/edit)."));
            }
            ui.label(faint(l!("The conversation after this message will be removed and its text will return to the input box. Changes made via bash are not rewound.", "Розмова після повідомлення зникне, а його текст повернеться в поле вводу. Зміни, зроблені через bash, не відкочуються.")));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary(ui, l!("↶ Rewind", "↶ Відкотити")).clicked() {
                    yes = true;
                }
                if chip(ui, l!("Cancel", "Скасувати"), false).clicked() {
                    close = true;
                }
            });
        });
        if yes {
            app.rewind(i);
            close = true;
        }
        if close {
            app.ui.confirm_rewind = None;
        }
    }
    if let Some((i, preset)) = app.ui.confirm_start.clone() {
        let snap = app.monitor.snap.lock().map(|s| s.clone()).unwrap_or_default();
        let vram = snap.gpu.as_ref().map(|g| format!("{:.1} / {:.1} GB ({:.0}%)", crate::sysmon::gib(g.vram_used), crate::sysmon::gib(g.vram_total), g.vram_pct())).unwrap_or_default();
        let name = app.cfg.backends.get(i).map(|b| b.name.clone()).unwrap_or_default();
        let mut close = false;
        let mut force = false;
        close |= modal(ctx, "confirm_start", l!("GPU is already busy", "GPU уже зайнятий"), 420.0, |ui| {
            ui.label(lf!("VRAM: {vram}. Another model is probably running — {name} may not fit into 12 GB.", "VRAM: {vram}. Ймовірно, вже працює інша модель — запуск {name} може не влізти в 12 GB."));
            ui.label(dim(l!("Stop the other server in the list below or force start (--force).", "Зупини інший сервер у списку нижче або запусти примусово (--force).")));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if chip(ui, RichText::new(l!("▶ Start with --force", "▶ Запустити з --force")).color(YELLOW), false).clicked() {
                    force = true;
                }
                if chip(ui, l!("Cancel", "Скасувати"), false).clicked() {
                    close = true;
                }
            });
        });
        if force {
            if let Some(b) = app.cfg.backends.get(i).cloned() {
                app.bg(move || crate::backends::start(&b, preset.as_deref(), true).map(|_| lf!("{}: started (--force)", "{}: старт (--force)", b.name)));
            }
            close = true;
        }
        if close {
            app.ui.confirm_start = None;
        }
    }
    toast(app, ctx);
}

fn pages() -> [(&'static str, &'static str); 5] {
    [
        ("⚙", l!("General", "Загальні")),
        ("🔌", l!("Connection", "Підключення")),
        ("⚡", l!("Agent and tools", "Агент та інструменти")),
        ("🖥", l!("Local models", "Локальні моделі")),
        ("📁", l!("Data", "Дані")),
    ]
}

/// Заголовок розділу і пояснення під ним.
fn section(ui: &mut egui::Ui, title: &str, sub: &str) {
    ui.add_space(10.0);
    ui.label(bold(title, 13.5));
    if !sub.is_empty() {
        ui.label(faint(sub));
    }
    ui.add_space(4.0);
}

/// Рядок «назва ліворуч — контрол праворуч».
fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let r = ui.label(dim(label));
        if !tip.is_empty() {
            r.on_hover_text(tip);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
}

fn expert(ui: &mut egui::Ui, id: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(12.0);
    egui::CollapsingHeader::new(RichText::new(l!("Advanced settings", "Експертні налаштування")).size(12.5).color(DIM)).id_salt(id).default_open(false).show(ui, |ui| {
        egui::Frame::none().fill(CARD).rounding(10.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    });
}

fn settings(app: &mut DamaskApp, ctx: &egui::Context) {
    let mut close = false;
    let h = (ctx.screen_rect().height() * 0.78).min(640.0);
    close |= modal(ctx, "settings", l!("Settings", "Налаштування"), 780.0, |ui| {
        ui.horizontal_top(|ui| {
            // навігація
            ui.vertical(|ui| {
                ui.set_width(180.0);
                ui.set_min_height(h);
                for (i, (ic, name)) in pages().iter().enumerate() {
                    let on = app.ui.settings_page == i;
                    let r = ui.add(
                        egui::Button::new(RichText::new(format!("{ic}   {name}")).size(13.0).color(if on { TX } else { DIM }))
                            .fill(if on { CARD2 } else { Color32::TRANSPARENT })
                            .stroke(Stroke::NONE)
                            .rounding(8.0)
                            .min_size(Vec2::new(180.0, 32.0)),
                    );
                    if r.clicked() {
                        app.ui.settings_page = i;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.label(faint(format!("Damask Harness v{}", env!("CARGO_PKG_VERSION"))));
                });
            });
            ui.add(egui::Separator::default().vertical());
            ui.vertical(|ui| {
                egui::ScrollArea::vertical().id_salt(("settings_page", app.ui.settings_page)).max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.0);
                    match app.ui.settings_page {
                        0 => page_general(app, ui),
                        1 => page_connection(app, ui),
                        2 => page_agent(app, ui),
                        3 => page_models(app, ui),
                        _ => page_data(app, ui),
                    }
                });
            });
        });
    });
    if close {
        app.save_cfg();
        app.ui.settings = false;
    }
}

fn page_general(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, l!("Access mode", "Режим доступу"), l!("What the agent may do without asking.", "Що агент може робити без питань."));
    for (p, title, sub) in [
        (Permission::Auto, l!("⚡ Auto", "⚡ Авто"), l!("acts on its own: commands, writing and editing files — for autonomous work", "діє сам: команди, запис і редагування файлів — для автономної роботи")),
        (Permission::Ask, l!("🔒 Ask", "🔒 Питати"), l!("asks for permission before bash, write, edit and fetch", "перед bash, write, edit і fetch показує запит на дозвіл")),
    ] {
        let on = app.cfg.permission == p;
        let r = egui::Frame::none().fill(if on { CARD2 } else { CARD }).stroke(Stroke::new(1.0, if on { ACC } else { LINE })).rounding(10.0).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(title, 13.0));
            ui.label(faint(sub));
        });
        if r.response.interact(Sense::click()).clicked() {
            app.cfg.permission = p;
            app.save_cfg();
        }
        ui.add_space(4.0);
    }
    section(ui, l!("Interface", "Інтерфейс"), "");
    row(ui, "Language · Мова", "", |ui| {
        for lang in crate::i18n::Lang::ALL.iter().rev() {
            if chip(ui, lang.native(), crate::i18n::get() == *lang).clicked() && crate::i18n::get() != *lang {
                crate::i18n::set(*lang);
                app.cfg.ui.lang = lang.code().into();
                // сесії зі стандартною назвою — новою мовою
                for s in app.cfg.sessions.iter_mut() {
                    if s.name == "New session" || s.name == "Нова сесія" {
                        s.name = super::new_session_name().into();
                    }
                }
                app.save_cfg();
            }
        }
    });
    row(ui, l!("Scale", "Масштаб"), l!("Size of the whole interface", "Розмір усього інтерфейсу"), |ui| {
        for (l, v) in [("130%", 1.3), ("115%", 1.15), ("100%", 1.0), ("90%", 0.9)] {
            if chip(ui, l, (app.cfg.ui.scale - v).abs() < 0.01).clicked() {
                app.cfg.ui.scale = v;
                app.save_cfg();
            }
        }
    });
    let mut changed = false;
    changed |= ui.checkbox(&mut app.cfg.ui.status_monitor, l!("Show VRAM in the status bar (details on hover)", "Показувати VRAM у рядку стану (деталі — за наведенням)")).changed();
    changed |= ui.checkbox(&mut app.cfg.ui.auto_panel, l!("Open the “Plan” panel when the agent makes a plan", "Відкривати панель «План», коли агент складає план")).changed();
    changed |= ui.checkbox(&mut app.cfg.ui.show_thinking, l!("Show the model's thinking (collapsed)", "Показувати хід міркувань моделі (згорнуто)")).changed();
    section(ui, l!("Startup", "Запуск"), "");
    changed |= ui.checkbox(&mut app.cfg.ui.auto_connect, l!("Find and connect a local AI at startup if the current one does not respond", "Шукати й підключати локальний ШІ при старті, якщо поточний не відповідає")).changed();
    if changed {
        app.save_cfg();
    }
    section(ui, l!("Keyboard shortcuts", "Гарячі клавіші"), "");
    for (k, d) in [
        ("Enter", l!("send", "надіслати")),
        ("Shift+Enter", l!("new line", "новий рядок")),
        ("Ctrl+Enter", l!("autonomous mode", "автономний режим")),
        ("Esc", l!("close menu / stop", "закрити меню / зупинити")),
        ("Ctrl+K", l!("command palette", "командна палітра")),
        ("Ctrl+T", l!("new session", "нова сесія")),
        ("Ctrl+,", l!("settings", "налаштування")),
    ] {
        row(ui, d, "", |ui| {
            ui.label(RichText::new(k).monospace().size(12.0).color(DIM));
        });
    }
}

fn page_connection(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, l!("Model", "Модель"), l!("The harness works with any OpenAI-compatible server: Damask Engine, PolyStrata, llama.cpp, Ollama, LM Studio, vLLM.", "Харнес працює з будь-яким OpenAI-сумісним сервером: Damask Engine, PolyStrata, llama.cpp, Ollama, LM Studio, vLLM."));
    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(10.0).inner_margin(Margin::symmetric(12.0, 10.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (col, t) = match &app.conn {
                Conn::Online => (GREEN, format!("{} · {}", app.server_name(), app.active().model)),
                Conn::Checking => (YELLOW, l!("checking…", "перевіряю…").into()),
                Conn::Offline(_) => (RED, lf!("{} is not responding", "{} не відповідає", app.server_name())),
            };
            led_color(ui, col);
            let r = ui.label(RichText::new(t).size(13.0).color(TX));
            if let Conn::Offline(e) = &app.conn {
                r.on_hover_text(e);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, l!("Change…", "Змінити…")).clicked() {
                    app.ui.connect = true;
                    app.discover(false);
                }
            });
        });
    });
    expert(ui, "exp_conn", |ui| {
        egui::Grid::new("api").num_columns(2).spacing(Vec2::new(12.0, 8.0)).show(ui, |ui| {
            ui.label(dim(l!("API address", "Адреса API")));
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.base_url).desired_width(330.0));
            ui.end_row();
            ui.label(dim(l!("API key", "API-ключ")));
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.api_key).password(true).desired_width(330.0).hint_text(l!("empty for local servers", "порожньо для локальних")));
            ui.end_row();
            ui.label(dim(l!("Model name", "Назва моделі")));
            ui.add(egui::TextEdit::singleline(&mut app.active_mut().model).desired_width(330.0));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if chip(ui, l!("Test", "Перевірити"), false).clicked() {
                app.ui.conn_test = Some(l!("checking…", "перевіряю…").into());
                app.save_cfg();
                app.fetch_models();
            }
            if let Some(t) = &app.ui.conn_test {
                ui.label(RichText::new(t).size(12.0).color(if t.starts_with('✓') { GREEN } else if t.starts_with('✗') { RED } else { DIM }));
            }
        });
        ui.add_space(8.0);
        ui.separator();
        row(ui, l!("Context window", "Вікно контексту"), l!("Must match the server's -c. Compaction starts at 75%.", "Має збігатися з -c сервера. Стиснення починається на 75%."), |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.api.ctx_tokens).range(2048..=1_048_576).speed(256));
            for (l, v) in [("128k", 131072), ("64k", 65536), ("32k", 32768), ("16k", 16384)] {
                if chip(ui, l, app.cfg.api.ctx_tokens == v).clicked() {
                    app.cfg.api.ctx_tokens = v;
                }
            }
        });
        row(ui, l!("Response limit", "Ліміт відповіді"), l!("Maximum tokens in a single model response", "Максимум токенів однієї відповіді моделі"), |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.api.max_out_tokens).range(256..=32768).speed(64).suffix(l!(" tok", " ток.")));
        });
        row(ui, l!("Temperature", "Температура"), l!("Lower is more precise and stable (0.1–0.3 for code)", "Нижче — точніше й стабільніше (для коду 0.1–0.3)"), |ui| {
            ui.add(egui::Slider::new(&mut app.cfg.api.temperature, 0.0..=1.2).step_by(0.05));
        });
    });
}

fn page_agent(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, l!("Tools", "Інструменти"), l!("Always built in: bash, read, write, edit, ls, grep, todo.", "Вбудовані завжди: bash, read, write, edit, ls, grep, todo."));
    if ui.checkbox(&mut app.cfg.web_tool, l!("🌐 Read web pages (fetch)", "🌐 Читання веб-сторінок (fetch)")).on_hover_text(l!("Adds ~60 schema tokens; pages are expensive for the context", "Додає ~60 токенів схеми; сторінки дорогі для контексту")).changed() {
        app.save_cfg();
    }
    section(ui, l!("MCP servers", "MCP-сервери"), l!("External tools over stdio. Connected once and kept alive between requests.", "Зовнішні інструменти через stdio. Підключаються один раз і живуть між запитами."));
    let mut remove = None;
    for (i, s) in app.cfg.mcp_servers.iter_mut().enumerate() {
        let st = app.mcp_status.iter().find(|m| m.name == s.name);
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.enabled, "");
            led(ui, s.enabled && st.map(|m| m.tools > 0).unwrap_or(false));
            ui.label(bold(&s.name, 12.5)).on_hover_text(format!("{} {}", s.command, s.args.join(" ")));
            if let Some(m) = st {
                ui.label(faint(if m.tools > 0 { lf!("{} tools", "{} тулів", m.tools) } else if m.error.is_some() { l!("error", "помилка").into() } else { String::new() })).on_hover_text(m.error.clone().unwrap_or_default());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon(ui, "🗑", l!("Delete", "Видалити")).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        app.cfg.mcp_servers.remove(i);
    }
    ui.horizontal(|ui| {
        let (n, c, a) = &mut app.ui.new_mcp;
        ui.add(egui::TextEdit::singleline(n).desired_width(80.0).hint_text(l!("name", "ім'я")));
        ui.add(egui::TextEdit::singleline(c).desired_width(150.0).hint_text(l!("command (npx…)", "команда (npx…)")));
        ui.add(egui::TextEdit::singleline(a).desired_width(140.0).hint_text(l!("arguments", "аргументи")));
        if chip(ui, l!("+ Add", "+ Додати"), false).clicked() && !n.trim().is_empty() && !c.trim().is_empty() {
            let srv = McpServer { name: n.trim().into(), command: c.trim().into(), args: a.split_whitespace().map(String::from).collect(), enabled: true };
            app.cfg.mcp_servers.push(srv);
            app.ui.new_mcp = Default::default();
        }
    });
    section(ui, l!("Skills and project instructions", "Скіли та інструкції проєкту"), l!("AGENTS.md and .damask/skills/*/SKILL.md are picked up automatically (“Project” panel).", "AGENTS.md і .damask/skills/*/SKILL.md підхоплюються автоматично (панель «Проєкт»)."));
    expert(ui, "exp_agent", |ui| {
        row(ui, l!("Steps per turn", "Ліміт кроків за хід"), l!("How many tool calls the agent may make before answering", "Скільки викликів тулів агент може зробити до відповіді"), |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.max_steps).range(5..=300));
        });
        ui.label(faint(l!("The context is compacted at 75%: old tool outputs are masked first (no model call), a summary is made only if that is not enough. System prompt is ~1.2k characters.", "Контекст стискається на 75%: спершу маскуються старі виводи тулів (без виклику моделі), саммарі — лише якщо цього мало. Системний промпт ~1.2k символів.")));
    });
}

fn page_models(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, l!("Local models", "Локальні моделі"), l!("Start, stop and status are in the “System” panel. Launch commands are here.", "Старт, стоп і статус — у панелі «Система». Тут — команди запуску."));
    if chip(ui, l!("🖥 Open the “System” panel", "🖥 Відкрити панель «Система»"), false).clicked() {
        app.cfg.show_right = true;
        app.ui.tab = Tab::System;
        app.ui.settings = false;
    }
    ui.add_space(6.0);
    // id — за індексом, не за назвою: назву редагують тут же, і зі зміною id секція згорталась, а поле втрачало фокус
    for (bi, b) in app.cfg.backends.iter_mut().enumerate() {
        egui::CollapsingHeader::new(RichText::new(&b.name).size(13.0)).id_salt(("be", bi)).show(ui, |ui| {
            egui::Grid::new(("beg", bi)).num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
                ui.label(dim(l!("Name", "Назва")));
                ui.text_edit_singleline(&mut b.name);
                ui.end_row();
                if b.kind != BackendKind::App {
                    ui.label(dim(l!("Address", "Адреса")));
                    ui.add(egui::TextEdit::singleline(&mut b.url).desired_width(380.0));
                    ui.end_row();
                }
                ui.label(dim(l!("Start", "Старт")));
                ui.add(egui::TextEdit::singleline(&mut b.start).desired_width(380.0).font(egui::TextStyle::Monospace));
                ui.end_row();
                if b.kind == BackendKind::OpenAi {
                    ui.label(dim(l!("Stop", "Стоп")));
                    ui.add(egui::TextEdit::singleline(&mut b.stop).desired_width(380.0).font(egui::TextStyle::Monospace));
                    ui.end_row();
                    ui.label(dim(l!("Console", "Консоль")));
                    ui.checkbox(&mut b.console, l!("visible window with logs", "видиме вікно з логами"));
                    ui.end_row();
                }
            });
            if !b.presets.is_empty() {
                ui.label(faint(lf!("presets ({{preset}} in the command): {}", "пресети ({{preset}} у команді): {}", b.presets.iter().map(|p| p.key.as_str()).collect::<Vec<_>>().join(", "))));
            }
        });
    }
    ui.add_space(8.0);
    if chip(ui, l!("↺ Reset to defaults", "↺ Скинути до стандартних"), false).on_hover_text(l!("Damask Engine, PolyStrata, Bonsai, Ollama, Strata with your .cmd scripts", "Damask Engine, PolyStrata, Bonsai, Ollama, Strata з твоїми .cmd-скриптами")).clicked() {
        app.cfg.backends = crate::config::default_backends();
        app.save_cfg();
    }
}

fn page_data(app: &mut DamaskApp, ui: &mut egui::Ui) {
    let dir = crate::config::data_dir();
    section(ui, l!("Where data is stored", "Де зберігаються дані"), l!("Settings are in config.json, each session is a separate file in sessions/.", "Налаштування — config.json, кожна сесія — окремий файл у sessions/."));
    ui.label(RichText::new(dir.display().to_string()).monospace().size(12.0).color(TX));
    ui.horizontal(|ui| {
        if chip(ui, l!("📂 Open folder", "📂 Відкрити папку"), false).clicked() {
            super::open_path(&dir);
        }
        if chip(ui, l!("🌍 Global skills", "🌍 Глобальні скіли"), false).clicked() {
            let d = crate::project::global_skills_dir();
            let _ = std::fs::create_dir_all(&d);
            super::open_path(&d);
        }
    });
    section(ui, l!("Current session", "Поточна сесія"), "");
    ui.horizontal(|ui| {
        if chip(ui, l!("⬇ Export to Markdown", "⬇ Експорт у Markdown"), false).clicked() {
            app.export();
        }
        if chip(ui, l!("⌫ Clear history", "⌫ Очистити історію"), false).clicked() {
            app.clear_session();
        }
    });
    ui.add_space(10.0);
    ui.label(faint(l!("The MK_HARNESS_HOME variable overrides the data folder (handy for portable mode).", "Змінна MK_HARNESS_HOME перевизначає папку даних (зручно для портативного режиму).")));
}

/// Вікно «Підключення до ШІ»: знайдені сервери й моделі — клік і готово.
fn connect(app: &mut DamaskApp, ctx: &egui::Context) {
    let mut close = false;
    let mut pick: Option<(usize, String)> = None;
    // щойно відкрили (будь-яким шляхом: кнопка, палітра, порожній стан) — свіжий пошук
    let frame = ctx.cumulative_pass_nr();
    let just_opened = ctx.data_mut(|d| {
        let k = egui::Id::new("connect_seen_frame");
        let prev: Option<u64> = d.get_temp(k);
        d.insert_temp(k, frame);
        prev.map_or(true, |p| p + 1 < frame)
    });
    if just_opened {
        app.discover(false);
    }
    close |= modal(ctx, "connect", l!("Connect to AI", "Підключення до ШІ"), 520.0, |ui| {
        ui.horizontal(|ui| {
            ui.label(faint(if app.scanning { l!("Searching this PC…", "Шукаю на цьому ПК…") } else { l!("Found on this PC", "Знайдено на цьому ПК") }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if app.scanning {
                    spinner(ui);
                } else if icon(ui, "⟳", l!("Search again", "Шукати знову")).clicked() {
                    app.discover(false);
                }
            });
        });
        ui.add_space(4.0);
        let cur_base = app.cfg.api.base_url.trim_end_matches('/').replace("://localhost", "://127.0.0.1");
        let cur_model = app.active().model.clone();
        egui::ScrollArea::vertical().max_height(ctx.screen_rect().height() * 0.55).show(ui, |ui| {
            for (fi, f) in app.found.iter().enumerate() {
                let here = f.base == cur_base;
                egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, if here { GREEN.linear_multiply(0.6) } else { LINE })).rounding(12.0).inner_margin(Margin::symmetric(12.0, 9.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        led(ui, true);
                        ui.label(bold(&f.name, 13.5));
                        ui.label(faint(f.base.trim_start_matches("http://127.0.0.1")));
                    });
                    if f.models.is_empty() {
                        ui.label(faint(l!("the server is running but did not return a model list", "сервер працює, але не віддав список моделей")));
                        if chip(ui, l!("Connect", "Підключити"), false).clicked() {
                            pick = Some((fi, String::new()));
                        }
                    }
                    for m in f.models.iter().take(12) {
                        let on = here && *m == cur_model;
                        let r = ui.add(
                            egui::Button::new(RichText::new(format!("{}  {}", if on { "✓" } else { " " }, m)).size(12.5).color(if on { GREEN } else { TX }))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .rounding(7.0)
                                .min_size(Vec2::new(ui.available_width(), 26.0)),
                        );
                        if r.on_hover_text(l!("Click to connect to this model", "Клік — підключитися до цієї моделі")).clicked() {
                            pick = Some((fi, m.clone()));
                        }
                    }
                    if f.models.len() > 12 {
                        ui.label(faint(lf!("… and {} more", "… і ще {}", f.models.len() - 12)));
                    }
                });
                ui.add_space(6.0);
            }
            if app.found.is_empty() && !app.scanning {
                egui::Frame::none().fill(CARD).rounding(12.0).inner_margin(Margin::same(14.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold(l!("Nothing found", "Нічого не знайдено"), 13.5));
                    ui.label(faint(l!("No local server is responding. Start a model — it is one click in the “System” panel.", "Жоден локальний сервер не відповідає. Запусти модель — це один клік у панелі «Система».")));
                    ui.add_space(6.0);
                    if primary(ui, l!("▶ Start a local model", "▶ Запустити локальну модель")).clicked() {
                        app.cfg.show_right = true;
                        app.ui.tab = Tab::System;
                        app.ui.connect = false;
                    }
                });
            }
        });
        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new(l!("Enter address manually", "Ввести адресу вручну")).size(12.0).color(DIM)).id_salt("manual_conn").show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.base_url).desired_width(f32::INFINITY).hint_text("http://127.0.0.1:8080/v1"));
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.api_key).password(true).desired_width(f32::INFINITY).hint_text(l!("API key (if required)", "API-ключ (якщо потрібен)")));
            if chip(ui, l!("Connect", "Підключити"), false).clicked() {
                app.save_cfg();
                app.fetch_models();
                app.ui.connect = false;
            }
        });
    });
    if let Some((fi, m)) = pick {
        app.connect_to(fi, if m.is_empty() { None } else { Some(m) });
        close = true;
    }
    if close {
        app.ui.connect = false;
    }
}

fn complex(app: &mut DamaskApp, ctx: &egui::Context) {
    let close = modal(ctx, "complex", l!("Autonomous work", "Автономна робота"), 560.0, |ui| {
        ui.label(dim(l!("Turn on “⟳ Autonomous” in the input box and describe the task — the agent will go through the stages below on its own.", "Увімкни «⟳ Автономно» в полі вводу і опиши задачу — агент пройде етапи нижче сам.")));
        ui.add_space(8.0);
        ui.checkbox(&mut app.ui.plan_first, l!("Plan first — I will review it and press “Run plan”", "Спершу лише план — я перевірю і натисну «Виконати за планом»"));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(dim(l!("Duration:", "Тривалість:")));
            if chip(ui, l!("Until the plan is done", "До виконання плану"), !app.ui.complex_timed).clicked() {
                app.ui.complex_timed = false;
            }
            if chip(ui, l!("Timed", "По часу"), app.ui.complex_timed).on_hover_text(l!("After the plan is done, keep improving until time is up", "Після виконання — покращення до кінця часу")).clicked() {
                app.ui.complex_timed = true;
            }
            if app.ui.complex_timed {
                ui.add(egui::TextEdit::singleline(&mut app.ui.complex_minutes).desired_width(40.0));
                ui.label(dim(l!("min", "хв")));
            }
        });
        ui.horizontal(|ui| {
            ui.label(dim(l!("Max rounds:", "Макс. раундів:"))).on_hover_text(l!("A round is one agent turn with several tool calls", "Раунд — один хід агента з кількома тулами"));
            ui.add(egui::DragValue::new(&mut app.ui.complex_rounds).range(2..=100));
        });
        ui.add_space(10.0);
        let mut stages: Vec<(&str, &str, &str)> = Vec::new();
        if app.ui.plan_first {
            stages.push(("📋", l!("1 · Plan", "1 · План"), l!("only a project review and a plan in todo — no files are changed", "лише огляд проєкту і план у todo — файли не змінюються")));
            stages.push(("▶", l!("2 · Run plan", "2 · Виконати за планом"), l!("your button: the agent carries out each item", "твоя кнопка: агент виконує кожен пункт")));
        } else {
            stages.push(("📋", l!("Plan + execution", "План + виконання"), l!("the agent makes a plan and carries it out right away", "агент складає план і одразу виконує")));
        }
        stages.push(("✅", if app.ui.plan_first { l!("3 · Verification", "3 · Перевірка") } else { l!("Verification", "Перевірка") }, l!("build/tests; failure → back to execution", "збірка/тести; провал → назад до виконання")));
        if app.ui.complex_timed {
            stages.push(("🔁", l!("Improve until time is up", "Покращення до кінця часу"), l!("edge cases, simplification, documentation — without breaking anything", "edge-кейси, спрощення, документація — без поломок")));
        }
        for (ic, name, sub) in stages {
            stage_row(ui, ic, name, sub);
        }
        ui.add_space(4.0);
        ui.label(faint(lf!(
            "Access: {}. Progress is shown in the “Plan” panel. Esc to stop.",
            "Доступ: {}. Хід видно в панелі «План». Esc — зупинити.",
            if app.cfg.permission == Permission::Auto { l!("Auto (full autonomy)", "Авто (повна автономність)") } else { l!("Ask (will ask for permission)", "Питати (буде запитувати дозвіл)") }
        )));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = if app.ui.autonomous { l!("Done", "Готово") } else { l!("Turn on autonomous mode", "Увімкнути автономний режим") };
            if primary(ui, label).clicked() {
                app.ui.autonomous = true;
                app.ui.complex = false;
                app.ui.focus_input = true;
            }
            if app.ui.autonomous && chip(ui, l!("Turn off", "Вимкнути"), false).clicked() {
                app.ui.autonomous = false;
                app.ui.complex = false;
            }
        });
    });
    if close {
        app.ui.complex = false;
    }
}

fn stage_row(ui: &mut egui::Ui, ic: &str, name: &str, sub: &str) {
    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::symmetric(12.0, 7.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(ic).size(15.0));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(bold(name, 12.5));
                ui.label(faint(sub));
            });
        });
    });
}

fn ask(app: &mut DamaskApp, ctx: &egui::Context) {
    let Some((tool, detail, _)) = app.ask.clone() else { return };
    let mut answer: Option<Approval> = None;
    // Enter схвалює лише коли фокус не в полі вводу (інакше Enter у плані/перейменуванні схвалив би bash)
    let no_focus = ctx.memory(|m| m.focused().is_none());
    let enter = no_focus && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    if enter {
        answer = Some(Approval::Yes);
    }
    let closed = modal(ctx, "ask", l!("🔒 The agent asks for permission", "🔒 Агент просить дозволу"), 520.0, |ui| {
        ui.label(lf!("Run tool “{tool}”:", "Виконати тул «{tool}»:"));
        egui::Frame::none().fill(CODE_BG).rounding(8.0).inner_margin(Margin::same(10.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(short(&detail, 1200)).monospace().size(12.5).color(TX)).wrap());
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if primary(ui, l!("Allow  Enter", "Дозволити  Enter")).clicked() {
                answer = Some(Approval::Yes);
            }
            if chip(ui, l!("Allow all for this run", "Дозволяти все в цьому запуску"), false).clicked() {
                answer = Some(Approval::Always);
            }
            if paint_btn(ui, RichText::new(l!("Deny  Esc", "Відхилити  Esc")).size(12.5), RED, Some(CARD2), HOVER2, Stroke::new(1.0, LINE), 8.0, 0.0).clicked() {
                answer = Some(Approval::No);
            }
        });
    });
    if closed {
        answer = Some(Approval::No);
    }
    if let Some(a) = answer {
        if let Some((_, _, tx)) = app.ask.take() {
            let _ = tx.send(a);
        }
    }
}

enum PalItem {
    Session(usize),
    NewSession,
    Complex,
    Settings,
    Folder,
    Compact,
    Export,
    Clear,
    Tab(Tab),
    TogglePanel,
    Models,
}

fn palette(app: &mut DamaskApp, ctx: &egui::Context) {
    // спершу дії, потім сесії (без запиту — лише 8 останніх, щоб дії не губились)
    let mut items: Vec<(String, String, PalItem)> = Vec::new();
    items.extend([
        (l!("+ New session", "+ Нова сесія").to_string(), "Ctrl+T".to_string(), PalItem::NewSession),
        (l!("⟳ Autonomous mode: on/off", "⟳ Автономний режим: увімк./вимк.").into(), "Ctrl+Enter".into(), PalItem::Complex),
        (l!("⬇ Models: Damask Engine and Qwen4", "⬇ Моделі: Damask Engine і Qwen4").into(), l!("download", "завантажити").into(), PalItem::Models),
        (l!("🖥 System: monitoring and models", "🖥 Система: моніторинг і моделі").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::System)),
        (l!("📋 Plan", "📋 План").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::Plan)),
        (l!("📡 Events", "📡 Події").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::Events)),
        (l!("📁 Project: AGENTS.md and skills", "📁 Проєкт: AGENTS.md і скіли").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::Project)),
        (l!("📂 Choose project folder", "📂 Вибрати папку проєкту").into(), "/cwd".into(), PalItem::Folder),
        (l!("🗜 Compact context", "🗜 Стиснути контекст").into(), "/compact".into(), PalItem::Compact),
        (l!("⬇ Export to Markdown", "⬇ Експорт у Markdown").into(), "/export".into(), PalItem::Export),
        (l!("⌫ Clear session", "⌫ Очистити сесію").into(), "/clear".into(), PalItem::Clear),
        (l!("◧ Show/hide right panel", "◧ Показати/сховати праву панель").into(), "".into(), PalItem::TogglePanel),
        (l!("⚙ Settings", "⚙ Налаштування").into(), "Ctrl+,".into(), PalItem::Settings),
    ]);
    let mut order: Vec<usize> = (0..app.cfg.sessions.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(app.cfg.sessions[i].updated));
    if app.ui.palette_q.trim().is_empty() {
        order.truncate(8);
    }
    items.extend(order.into_iter().map(|i| (format!("💬 {}", app.cfg.sessions[i].name), l!("session", "сесія").to_string(), PalItem::Session(i))));
    let q = app.ui.palette_q.to_lowercase();
    let filtered: Vec<usize> = items.iter().enumerate().filter(|(_, (t, h, _))| q.is_empty() || t.to_lowercase().contains(&q) || h.to_lowercase().contains(&q)).map(|(i, _)| i).collect();
    let (down, up, enter) = ctx.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)));
    if down {
        app.ui.palette_sel = (app.ui.palette_sel + 1).min(filtered.len().saturating_sub(1));
    }
    if up {
        app.ui.palette_sel = app.ui.palette_sel.saturating_sub(1);
    }
    app.ui.palette_sel = app.ui.palette_sel.min(filtered.len().saturating_sub(1));
    let mut chosen: Option<usize> = if enter { filtered.get(app.ui.palette_sel).copied() } else { None };
    let close = modal(ctx, "palette", l!("Command palette", "Командна палітра"), 520.0, |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut app.ui.palette_q).hint_text(l!("Search sessions and actions…", "Пошук сесій і дій…")).desired_width(f32::INFINITY));
        r.request_focus();
        if r.changed() {
            app.ui.palette_sel = 0;
        }
        ui.add_space(6.0);
        if filtered.is_empty() {
            ui.add_space(6.0);
            ui.label(faint(l!("Nothing found", "Нічого не знайдено")));
        }
        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            for (k, &idx) in filtered.iter().enumerate() {
                let (t, h, _) = &items[idx];
                let on = k == app.ui.palette_sel;
                // компактний рядок 32px: текст ліворуч, підказка праворуч
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                    app.ui.palette_sel = k;
                }
                let p = ui.painter();
                if on {
                    p.rect_filled(rect, 8.0, CARD2);
                }
                let tg = p.layout_no_wrap(short(t, 60), egui::FontId::proportional(13.0), if on { TX } else { DIM });
                p.galley(egui::pos2(rect.left() + 12.0, rect.center().y - tg.size().y / 2.0), tg, TX);
                let hg = p.layout_no_wrap(h.clone(), egui::FontId::proportional(11.5), FAINT);
                p.galley(egui::pos2(rect.right() - 12.0 - hg.size().x, rect.center().y - hg.size().y / 2.0), hg, FAINT);
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if on && (down || up) {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    chosen = Some(idx);
                }
            }
        });
    });
    if let Some(idx) = chosen {
        app.ui.palette = false;
        match items.swap_remove(idx).2 {
            PalItem::Session(i) => app.switch_session(i),
            PalItem::NewSession => app.new_session(),
            PalItem::Complex => app.ui.autonomous = !app.ui.autonomous,
            PalItem::Settings => app.ui.settings = true,
            PalItem::Models => super::model_manager::open(app),
            PalItem::Folder => app.pick_folder(),
            PalItem::Compact => app.start(Job::Compact, ctx),
            PalItem::Export => app.export(),
            PalItem::Clear => app.clear_session(),
            PalItem::Tab(t) => {
                app.cfg.show_right = true;
                app.ui.tab = t;
            }
            PalItem::TogglePanel => app.cfg.show_right = !app.cfg.show_right,
        }
    } else if close {
        app.ui.palette = false;
    }
}

fn toast(app: &mut DamaskApp, ctx: &egui::Context) {
    let Some((msg, t)) = &app.toast else { return };
    let alpha = (1.0 - (t.elapsed().as_secs_f32() - 3.4).max(0.0) / 0.6).clamp(0.0, 1.0);
    egui::Area::new(Id::new("toast")).order(Order::Tooltip).anchor(Align2::RIGHT_TOP, [-16.0, 60.0]).interactable(false).show(ctx, |ui| {
        egui::Frame::none()
            .fill(CARD2.linear_multiply(alpha))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0x2c, 0x44, 0x32).linear_multiply(alpha)))
            .rounding(11.0)
            .inner_margin(Margin::symmetric(16.0, 10.0))
            .shadow(ctx.style().visuals.popup_shadow)
            .show(ui, |ui| {
                ui.set_max_width(380.0);
                ui.add(egui::Label::new(RichText::new(msg).size(12.5).color(TX.linear_multiply(alpha))).wrap());
            });
    });
}
