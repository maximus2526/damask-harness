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
                        if icon(ui, "✕", "Закрити (Esc)").clicked() {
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
        close |= modal(ctx, "confirm_del", "Видалити сесію?", 360.0, |ui| {
            ui.label(format!("Сесію «{name}» і її історію буде видалено назавжди."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if paint_btn(ui, RichText::new("🗑 Видалити").size(12.5), RED, Some(CARD2), HOVER2, Stroke::new(1.0, LINE), 8.0, 0.0).clicked() {
                    yes = true;
                }
                if chip(ui, "Скасувати", false).clicked() {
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
        close |= modal(ctx, "confirm_rewind", "Відкотити до цього повідомлення?", 420.0, |ui| {
            if n > 0 {
                ui.label(format!("Файли, які агент змінив після нього, повернуться до попереднього стану ({n})."));
            } else {
                ui.label("Агент не змінював файлів після цього повідомлення (write/edit).");
            }
            ui.label(faint("Розмова після повідомлення зникне, а його текст повернеться в поле вводу. Зміни, зроблені через bash, не відкочуються."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary(ui, "↶ Відкотити").clicked() {
                    yes = true;
                }
                if chip(ui, "Скасувати", false).clicked() {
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
        close |= modal(ctx, "confirm_start", "GPU уже зайнятий", 420.0, |ui| {
            ui.label(format!("VRAM: {vram}. Ймовірно, вже працює інша модель — запуск {name} може не влізти в 12 GB."));
            ui.label(dim("Зупини інший сервер у списку нижче або запусти примусово (--force)."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if chip(ui, RichText::new("▶ Запустити з --force").color(YELLOW), false).clicked() {
                    force = true;
                }
                if chip(ui, "Скасувати", false).clicked() {
                    close = true;
                }
            });
        });
        if force {
            if let Some(b) = app.cfg.backends.get(i).cloned() {
                app.bg(move || crate::backends::start(&b, preset.as_deref(), true).map(|_| format!("{}: старт (--force)", b.name)));
            }
            close = true;
        }
        if close {
            app.ui.confirm_start = None;
        }
    }
    toast(app, ctx);
}

const PAGES: [(&str, &str); 5] = [("⚙", "Загальні"), ("🔌", "Підключення"), ("⚡", "Агент та інструменти"), ("🖥", "Локальні моделі"), ("📁", "Дані")];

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
    egui::CollapsingHeader::new(RichText::new("Експертні налаштування").size(12.5).color(DIM)).id_salt(id).default_open(false).show(ui, |ui| {
        egui::Frame::none().fill(CARD).rounding(10.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    });
}

fn settings(app: &mut DamaskApp, ctx: &egui::Context) {
    let mut close = false;
    let h = (ctx.screen_rect().height() * 0.78).min(640.0);
    close |= modal(ctx, "settings", "Налаштування", 780.0, |ui| {
        ui.horizontal_top(|ui| {
            // навігація
            ui.vertical(|ui| {
                ui.set_width(180.0);
                ui.set_min_height(h);
                for (i, (ic, name)) in PAGES.iter().enumerate() {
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
    section(ui, "Режим доступу", "Що агент може робити без питань.");
    for (p, title, sub) in [
        (Permission::Auto, "⚡ Авто", "діє сам: команди, запис і редагування файлів — для автономної роботи"),
        (Permission::Ask, "🔒 Питати", "перед bash, write, edit і fetch показує запит на дозвіл"),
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
    section(ui, "Інтерфейс", "");
    row(ui, "Масштаб", "Розмір усього інтерфейсу", |ui| {
        for (l, v) in [("130%", 1.3), ("115%", 1.15), ("100%", 1.0), ("90%", 0.9)] {
            if chip(ui, l, (app.cfg.ui.scale - v).abs() < 0.01).clicked() {
                app.cfg.ui.scale = v;
                app.save_cfg();
            }
        }
    });
    let mut changed = false;
    changed |= ui.checkbox(&mut app.cfg.ui.status_monitor, "Показувати VRAM у рядку стану (деталі — за наведенням)").changed();
    changed |= ui.checkbox(&mut app.cfg.ui.auto_panel, "Відкривати панель «План», коли агент складає план").changed();
    changed |= ui.checkbox(&mut app.cfg.ui.show_thinking, "Показувати хід міркувань моделі (згорнуто)").changed();
    section(ui, "Запуск", "");
    changed |= ui.checkbox(&mut app.cfg.ui.auto_connect, "Шукати й підключати локальний ШІ при старті, якщо поточний не відповідає").changed();
    if changed {
        app.save_cfg();
    }
    section(ui, "Гарячі клавіші", "");
    for (k, d) in [("Enter", "надіслати"), ("Shift+Enter", "новий рядок"), ("Ctrl+Enter", "автономний режим"), ("Esc", "закрити меню / зупинити"), ("Ctrl+K", "командна палітра"), ("Ctrl+T", "нова сесія"), ("Ctrl+,", "налаштування")] {
        row(ui, d, "", |ui| {
            ui.label(RichText::new(k).monospace().size(12.0).color(DIM));
        });
    }
}

fn page_connection(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, "Модель", "Харнес працює з будь-яким OpenAI-сумісним сервером: Damask Engine, PolyStrata, llama.cpp, Ollama, LM Studio, vLLM.");
    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(10.0).inner_margin(Margin::symmetric(12.0, 10.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (col, t) = match &app.conn {
                Conn::Online => (GREEN, format!("{} · {}", app.server_name(), app.active().model)),
                Conn::Checking => (YELLOW, "перевіряю…".into()),
                Conn::Offline(_) => (RED, format!("{} не відповідає", app.server_name())),
            };
            led_color(ui, col);
            let r = ui.label(RichText::new(t).size(13.0).color(TX));
            if let Conn::Offline(e) = &app.conn {
                r.on_hover_text(e);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, "Змінити…").clicked() {
                    app.ui.connect = true;
                    app.discover(false);
                }
            });
        });
    });
    expert(ui, "exp_conn", |ui| {
        egui::Grid::new("api").num_columns(2).spacing(Vec2::new(12.0, 8.0)).show(ui, |ui| {
            ui.label(dim("Адреса API"));
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.base_url).desired_width(330.0));
            ui.end_row();
            ui.label(dim("API-ключ"));
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.api_key).password(true).desired_width(330.0).hint_text("порожньо для локальних"));
            ui.end_row();
            ui.label(dim("Назва моделі"));
            ui.add(egui::TextEdit::singleline(&mut app.active_mut().model).desired_width(330.0));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if chip(ui, "Перевірити", false).clicked() {
                app.ui.conn_test = Some("перевіряю…".into());
                app.save_cfg();
                app.fetch_models();
            }
            if let Some(t) = &app.ui.conn_test {
                ui.label(RichText::new(t).size(12.0).color(if t.starts_with('✓') { GREEN } else if t.starts_with('✗') { RED } else { DIM }));
            }
        });
        ui.add_space(8.0);
        ui.separator();
        row(ui, "Вікно контексту", "Має збігатися з -c сервера. Стиснення починається на 75%.", |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.api.ctx_tokens).range(2048..=1_048_576).speed(256));
            for (l, v) in [("128k", 131072), ("64k", 65536), ("32k", 32768), ("16k", 16384)] {
                if chip(ui, l, app.cfg.api.ctx_tokens == v).clicked() {
                    app.cfg.api.ctx_tokens = v;
                }
            }
        });
        row(ui, "Ліміт відповіді", "Максимум токенів однієї відповіді моделі", |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.api.max_out_tokens).range(256..=32768).speed(64).suffix(" ток."));
        });
        row(ui, "Температура", "Нижче — точніше й стабільніше (для коду 0.1–0.3)", |ui| {
            ui.add(egui::Slider::new(&mut app.cfg.api.temperature, 0.0..=1.2).step_by(0.05));
        });
    });
}

fn page_agent(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, "Інструменти", "Вбудовані завжди: bash, read, write, edit, ls, grep, todo.");
    if ui.checkbox(&mut app.cfg.web_tool, "🌐 Читання веб-сторінок (fetch)").on_hover_text("Додає ~60 токенів схеми; сторінки дорогі для контексту").changed() {
        app.save_cfg();
    }
    section(ui, "MCP-сервери", "Зовнішні інструменти через stdio. Підключаються один раз і живуть між запитами.");
    let mut remove = None;
    for (i, s) in app.cfg.mcp_servers.iter_mut().enumerate() {
        let st = app.mcp_status.iter().find(|m| m.name == s.name);
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.enabled, "");
            led(ui, s.enabled && st.map(|m| m.tools > 0).unwrap_or(false));
            ui.label(bold(&s.name, 12.5)).on_hover_text(format!("{} {}", s.command, s.args.join(" ")));
            if let Some(m) = st {
                ui.label(faint(if m.tools > 0 { format!("{} тулів", m.tools) } else if m.error.is_some() { "помилка".into() } else { String::new() })).on_hover_text(m.error.clone().unwrap_or_default());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon(ui, "🗑", "Видалити").clicked() {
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
        ui.add(egui::TextEdit::singleline(n).desired_width(80.0).hint_text("ім'я"));
        ui.add(egui::TextEdit::singleline(c).desired_width(150.0).hint_text("команда (npx…)"));
        ui.add(egui::TextEdit::singleline(a).desired_width(140.0).hint_text("аргументи"));
        if chip(ui, "+ Додати", false).clicked() && !n.trim().is_empty() && !c.trim().is_empty() {
            let srv = McpServer { name: n.trim().into(), command: c.trim().into(), args: a.split_whitespace().map(String::from).collect(), enabled: true };
            app.cfg.mcp_servers.push(srv);
            app.ui.new_mcp = Default::default();
        }
    });
    section(ui, "Скіли та інструкції проєкту", "AGENTS.md і .damask/skills/*/SKILL.md підхоплюються автоматично (панель «Проєкт»).");
    expert(ui, "exp_agent", |ui| {
        row(ui, "Ліміт кроків за хід", "Скільки викликів тулів агент може зробити до відповіді", |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.max_steps).range(5..=300));
        });
        ui.label(faint("Контекст стискається на 75%: спершу маскуються старі виводи тулів (без виклику моделі), саммарі — лише якщо цього мало. Системний промпт ~1.2k символів."));
    });
}

fn page_models(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section(ui, "Локальні моделі", "Старт, стоп і статус — у панелі «Система». Тут — команди запуску.");
    if chip(ui, "🖥 Відкрити панель «Система»", false).clicked() {
        app.cfg.show_right = true;
        app.ui.tab = Tab::System;
        app.ui.settings = false;
    }
    ui.add_space(6.0);
    for b in app.cfg.backends.iter_mut() {
        egui::CollapsingHeader::new(RichText::new(&b.name).size(13.0)).id_salt(("be", b.name.clone())).show(ui, |ui| {
            egui::Grid::new(("beg", b.name.clone())).num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
                ui.label(dim("Назва"));
                ui.text_edit_singleline(&mut b.name);
                ui.end_row();
                if b.kind != BackendKind::App {
                    ui.label(dim("Адреса"));
                    ui.add(egui::TextEdit::singleline(&mut b.url).desired_width(380.0));
                    ui.end_row();
                }
                ui.label(dim("Старт"));
                ui.add(egui::TextEdit::singleline(&mut b.start).desired_width(380.0).font(egui::TextStyle::Monospace));
                ui.end_row();
                if b.kind == BackendKind::OpenAi {
                    ui.label(dim("Стоп"));
                    ui.add(egui::TextEdit::singleline(&mut b.stop).desired_width(380.0).font(egui::TextStyle::Monospace));
                    ui.end_row();
                    ui.label(dim("Консоль"));
                    ui.checkbox(&mut b.console, "видиме вікно з логами");
                    ui.end_row();
                }
            });
            if !b.presets.is_empty() {
                ui.label(faint(format!("пресети ({{preset}} у команді): {}", b.presets.iter().map(|p| p.key.as_str()).collect::<Vec<_>>().join(", "))));
            }
        });
    }
    ui.add_space(8.0);
    if chip(ui, "↺ Скинути до стандартних", false).on_hover_text("Damask Engine, PolyStrata, Bonsai, Ollama, Strata з твоїми .cmd-скриптами").clicked() {
        app.cfg.backends = crate::config::default_backends();
        app.save_cfg();
    }
}

fn page_data(app: &mut DamaskApp, ui: &mut egui::Ui) {
    let dir = crate::config::data_dir();
    section(ui, "Де зберігаються дані", "Налаштування — config.json, кожна сесія — окремий файл у sessions/.");
    ui.label(RichText::new(dir.display().to_string()).monospace().size(12.0).color(TX));
    ui.horizontal(|ui| {
        if chip(ui, "📂 Відкрити папку", false).clicked() {
            super::open_path(&dir);
        }
        if chip(ui, "🌍 Глобальні скіли", false).clicked() {
            let d = crate::project::global_skills_dir();
            let _ = std::fs::create_dir_all(&d);
            super::open_path(&d);
        }
    });
    section(ui, "Поточна сесія", "");
    ui.horizontal(|ui| {
        if chip(ui, "⬇ Експорт у Markdown", false).clicked() {
            app.export();
        }
        if chip(ui, "⌫ Очистити історію", false).clicked() {
            app.clear_session();
        }
    });
    ui.add_space(10.0);
    ui.label(faint("Змінна MK_HARNESS_HOME перевизначає папку даних (зручно для портативного режиму)."));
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
    close |= modal(ctx, "connect", "Підключення до ШІ", 520.0, |ui| {
        ui.horizontal(|ui| {
            ui.label(faint(if app.scanning { "Шукаю на цьому ПК…" } else { "Знайдено на цьому ПК" }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if app.scanning {
                    spinner(ui);
                } else if icon(ui, "⟳", "Шукати знову").clicked() {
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
                        ui.label(faint("сервер працює, але не віддав список моделей"));
                        if chip(ui, "Підключити", false).clicked() {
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
                        if r.on_hover_text("Клік — підключитися до цієї моделі").clicked() {
                            pick = Some((fi, m.clone()));
                        }
                    }
                    if f.models.len() > 12 {
                        ui.label(faint(format!("… і ще {}", f.models.len() - 12)));
                    }
                });
                ui.add_space(6.0);
            }
            if app.found.is_empty() && !app.scanning {
                egui::Frame::none().fill(CARD).rounding(12.0).inner_margin(Margin::same(14.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold("Нічого не знайдено", 13.5));
                    ui.label(faint("Жоден локальний сервер не відповідає. Запусти модель — це один клік у панелі «Система»."));
                    ui.add_space(6.0);
                    if primary(ui, "▶ Запустити локальну модель").clicked() {
                        app.cfg.show_right = true;
                        app.ui.tab = Tab::System;
                        app.ui.connect = false;
                    }
                });
            }
        });
        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new("Ввести адресу вручну").size(12.0).color(DIM)).id_salt("manual_conn").show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.base_url).desired_width(f32::INFINITY).hint_text("http://127.0.0.1:8080/v1"));
            ui.add(egui::TextEdit::singleline(&mut app.cfg.api.api_key).password(true).desired_width(f32::INFINITY).hint_text("API-ключ (якщо потрібен)"));
            if chip(ui, "Підключити", false).clicked() {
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
    let close = modal(ctx, "complex", "Автономна робота", 560.0, |ui| {
        ui.label(dim("Увімкни «⟳ Автономно» в полі вводу і опиши задачу — агент пройде етапи нижче сам."));
        ui.add_space(8.0);
        ui.checkbox(&mut app.ui.plan_first, "Спершу лише план — я перевірю і натисну «Виконати за планом»");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(dim("Тривалість:"));
            if chip(ui, "До виконання плану", !app.ui.complex_timed).clicked() {
                app.ui.complex_timed = false;
            }
            if chip(ui, "По часу", app.ui.complex_timed).on_hover_text("Після виконання — покращення до кінця часу").clicked() {
                app.ui.complex_timed = true;
            }
            if app.ui.complex_timed {
                ui.add(egui::TextEdit::singleline(&mut app.ui.complex_minutes).desired_width(40.0));
                ui.label(dim("хв"));
            }
        });
        ui.horizontal(|ui| {
            ui.label(dim("Макс. раундів:")).on_hover_text("Раунд — один хід агента з кількома тулами");
            ui.add(egui::DragValue::new(&mut app.ui.complex_rounds).range(2..=100));
        });
        ui.add_space(10.0);
        let mut stages: Vec<(&str, &str, &str)> = Vec::new();
        if app.ui.plan_first {
            stages.push(("📋", "1 · План", "лише огляд проєкту і план у todo — файли не змінюються"));
            stages.push(("▶", "2 · Виконати за планом", "твоя кнопка: агент виконує кожен пункт"));
        } else {
            stages.push(("📋", "План + виконання", "агент складає план і одразу виконує"));
        }
        stages.push(("✅", if app.ui.plan_first { "3 · Перевірка" } else { "Перевірка" }, "збірка/тести; провал → назад до виконання"));
        if app.ui.complex_timed {
            stages.push(("🔁", "Покращення до кінця часу", "edge-кейси, спрощення, документація — без поломок"));
        }
        for (ic, name, sub) in stages {
            stage_row(ui, ic, name, sub);
        }
        ui.add_space(4.0);
        ui.label(faint(format!(
            "Доступ: {}. Хід видно в панелі «План». Esc — зупинити.",
            if app.cfg.permission == Permission::Auto { "Авто (повна автономність)" } else { "Питати (буде запитувати дозвіл)" }
        )));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = if app.ui.autonomous { "Готово" } else { "Увімкнути автономний режим" };
            if primary(ui, label).clicked() {
                app.ui.autonomous = true;
                app.ui.complex = false;
                app.ui.focus_input = true;
            }
            if app.ui.autonomous && chip(ui, "Вимкнути", false).clicked() {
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
    let closed = modal(ctx, "ask", "🔒 Агент просить дозволу", 520.0, |ui| {
        ui.label(format!("Виконати тул «{tool}»:"));
        egui::Frame::none().fill(CODE_BG).rounding(8.0).inner_margin(Margin::same(10.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(short(&detail, 1200)).monospace().size(12.5).color(TX)).wrap());
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if primary(ui, "Дозволити  Enter").clicked() {
                answer = Some(Approval::Yes);
            }
            if chip(ui, "Дозволяти все в цьому запуску", false).clicked() {
                answer = Some(Approval::Always);
            }
            if paint_btn(ui, RichText::new("Відхилити  Esc").size(12.5), RED, Some(CARD2), HOVER2, Stroke::new(1.0, LINE), 8.0, 0.0).clicked() {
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
        ("+ Нова сесія".to_string(), "Ctrl+T".to_string(), PalItem::NewSession),
        ("⟳ Автономний режим: увімк./вимк.".into(), "Ctrl+Enter".into(), PalItem::Complex),
        ("⬇ Моделі: Damask Engine і Qwen4".into(), "завантажити".into(), PalItem::Models),
        ("🖥 Система: моніторинг і моделі".into(), "панель".into(), PalItem::Tab(Tab::System)),
        ("📋 План".into(), "панель".into(), PalItem::Tab(Tab::Plan)),
        ("📡 Події".into(), "панель".into(), PalItem::Tab(Tab::Events)),
        ("📁 Проєкт: AGENTS.md і скіли".into(), "панель".into(), PalItem::Tab(Tab::Project)),
        ("📂 Вибрати папку проєкту".into(), "/cwd".into(), PalItem::Folder),
        ("🗜 Стиснути контекст".into(), "/compact".into(), PalItem::Compact),
        ("⬇ Експорт у Markdown".into(), "/export".into(), PalItem::Export),
        ("⌫ Очистити сесію".into(), "/clear".into(), PalItem::Clear),
        ("◧ Показати/сховати праву панель".into(), "".into(), PalItem::TogglePanel),
        ("⚙ Налаштування".into(), "Ctrl+,".into(), PalItem::Settings),
    ]);
    let mut order: Vec<usize> = (0..app.cfg.sessions.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(app.cfg.sessions[i].updated));
    if app.ui.palette_q.trim().is_empty() {
        order.truncate(8);
    }
    items.extend(order.into_iter().map(|i| (format!("💬 {}", app.cfg.sessions[i].name), "сесія".to_string(), PalItem::Session(i))));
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
    let close = modal(ctx, "palette", "Командна палітра", 520.0, |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut app.ui.palette_q).hint_text("Пошук сесій і дій…").desired_width(f32::INFINITY));
        r.request_focus();
        if r.changed() {
            app.ui.palette_sel = 0;
        }
        ui.add_space(6.0);
        if filtered.is_empty() {
            ui.add_space(6.0);
            ui.label(faint("Нічого не знайдено"));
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
