//! Модальні вікна: налаштування, автономна робота, доступ, палітра, підтвердження, тост.
use super::panels::short;
use super::theme::*;
use super::{Conn, Job, DamaskApp, Tab};
use crate::agent::Approval;
use crate::config::{BackendKind, McpServer, Permission, ProviderProfile};
use eframe::egui::{self, Align, Align2, Color32, Id, Layout, Margin, Order, RichText, Sense, Stroke, Vec2};
use std::collections::BTreeMap;

/// Модалка для інших модулів GUI.
pub fn modal_pub(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) -> bool {
    modal(ctx, id, title, width, body)
}

/// Модалка із затемненням фону. Повертає true, якщо клікнули поза вікном або ✕.
fn modal(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut close = false;
    let w = width.min((ctx.screen_rect().width() - 48.0).max(360.0));
    egui::Area::new(Id::new(id).with("bg")).order(Order::Middle).fixed_pos(egui::Pos2::ZERO).show(ctx, |ui| {
        let r = ctx.screen_rect();
        if ui.allocate_rect(r, Sense::click()).clicked() {
            close = true;
        }
        ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(175));
    });
    egui::Area::new(Id::new(id)).order(Order::Foreground).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        egui::Frame::none()
            .fill(Color32::from_rgb(0x12, 0x15, 0x1e))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0x2a, 0x32, 0x44)))
            .rounding(14.0)
            .inner_margin(Margin::ZERO)
            .shadow(ctx.style().visuals.window_shadow)
            .show(ui, |ui| {
                ui.set_width(w);
                let orig_spacing_y = ui.spacing().item_spacing.y;
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::Frame::none().inner_margin(Margin::symmetric(22.0, 12.0)).show(ui, |ui| {
                    ui.set_width(w - 44.0);
                    ui.spacing_mut().item_spacing.y = orig_spacing_y;
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(bold(title, 15.5));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon(ui, "✕", l!("Close (Esc)", "Закрити (Esc)")).clicked() {
                                close = true;
                            }
                        });
                    });
                });
                let (lr, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
                ui.painter().hline(lr.x_range(), lr.center().y, Stroke::new(1.0, LINE_SOFT));
                egui::Frame::none().inner_margin(Margin::symmetric(22.0, 18.0)).show(ui, |ui| {
                    ui.set_width(w - 44.0);
                    ui.spacing_mut().item_spacing.y = orig_spacing_y;
                    body(ui);
                });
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
    if app.ui.context_modal {
        context_inspector(app, ctx);
    }
    if app.ui.orchestra {
        super::orchestra_ui::show(app, ctx);
    }
    if app.ui.diff_modal.is_some() {
        diff_inspector(app, ctx);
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
        close |= modal(ctx, "confirm_del", l!("Delete session?", "Видалити сесію?"), 440.0, |ui| {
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
        close |= modal(ctx, "confirm_rewind", l!("Rewind to this message?", "Відкотити до цього повідомлення?"), 500.0, |ui| {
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
        close |= modal(ctx, "confirm_start", l!("GPU is already busy", "GPU уже зайнятий"), 500.0, |ui| {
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
    section_at(ui, title, sub, false);
}

fn section_at(ui: &mut egui::Ui, title: &str, sub: &str, first: bool) {
    if !first {
        ui.add_space(18.0);
    }
    ui.label(bold(title, 14.0));
    if !sub.is_empty() {
        ui.add_space(3.0);
        ui.add(egui::Label::new(dim(sub)).wrap());
    }
    ui.add_space(8.0);
}

/// Рядок «назва ліворуч — контрол праворуч».
fn row(ui: &mut egui::Ui, label: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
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
        egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(12.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            body(ui);
        });
    });
}

fn settings(app: &mut DamaskApp, ctx: &egui::Context) {
    let mut close = false;
    let h = (ctx.screen_rect().height() - 190.0).clamp(460.0, 720.0);
    close |= modal(ctx, "settings", l!("Settings", "Налаштування"), 960.0, |ui| {
        ui.horizontal_top(|ui| {
            // навігація
            ui.vertical(|ui| {
                ui.set_width(204.0);
                ui.set_min_height(h);
                ui.spacing_mut().item_spacing.y = 4.0;
                for (i, (ic, name)) in pages().iter().enumerate() {
                    let on = app.ui.settings_page == i;
                    let (rect, r) = ui.allocate_exact_size(Vec2::new(204.0, 36.0), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        if on {
                            p.rect_filled(rect, 9.0, ACC_SOFT);
                            let pill = egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 3.0, rect.center().y - 9.0),
                                Vec2::new(3.0, 18.0),
                            );
                            p.rect_filled(pill, 1.5, ACC);
                        } else if r.hovered() {
                            p.rect_filled(rect, 9.0, HOVER);
                        }
                        let col = if on { TX } else { DIM };
                        let g = p.layout_no_wrap(format!("{ic}   {name}"), egui::FontId::proportional(13.5), col);
                        p.galley(egui::pos2(rect.left() + 14.0, rect.center().y - g.size().y / 2.0), g, col);
                    }
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r.clicked() {
                        app.ui.settings_page = i;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.label(faint(format!("Damask Harness v{}", env!("CARGO_PKG_VERSION"))));
                });
            });
            ui.add_space(6.0);
            ui.add(egui::Separator::default().vertical());
            ui.add_space(6.0);
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("settings_page", app.ui.settings_page))
                    .min_scrolled_height(h)
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::none()
                            .inner_margin(Margin { left: 8.0, right: 14.0, top: 2.0, bottom: 12.0 })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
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
    });
    if close {
        app.save_cfg();
        app.ui.settings = false;
    }
}

fn page_general(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section_at(ui, l!("Access mode", "Режим доступу"), l!("What the agent may do without asking.", "Що агент може робити без питань."), true);
    let modes = [
        (Permission::Auto, l!("⚡ Auto", "⚡ Авто"), l!("acts on its own: commands, writing and editing files — for autonomous work", "діє сам: команди, запис і редагування файлів — для автономної роботи")),
        (Permission::Ask, l!("🔒 Ask", "🔒 Питати"), l!("asks for permission before bash, write, edit and fetch", "перед bash, write, edit і fetch показує запит на дозвіл")),
    ];
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.columns(2, |cols| {
            for (col, (p, title, sub)) in cols.iter_mut().zip(modes) {
                col.set_width(col.available_width());
                let on = app.cfg.permission == p;
                let r = egui::Frame::none()
                    .fill(if on { ACC_SOFT } else { CARD })
                    .stroke(if on { Stroke::new(1.5, ACC) } else { Stroke::new(1.0, LINE) })
                    .rounding(12.0)
                    .inner_margin(Margin::symmetric(16.0, 12.0))
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(84.0);
                        ui.horizontal(|ui| {
                            ui.set_min_height(22.0);
                            ui.label(bold(title, 13.5));
                            if on {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (badge, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                                    if ui.is_rect_visible(badge) {
                                        let p = ui.painter();
                                        p.circle_filled(badge.center(), 10.0, Color32::from_rgb(0x1b, 0x2d, 0x24));
                                        p.circle_stroke(badge.center(), 9.5, Stroke::new(1.0, GREEN.linear_multiply(0.6)));
                                        p.text(badge.center(), Align2::CENTER_CENTER, "✓", egui::FontId::proportional(11.5), GREEN);
                                    }
                                });
                            }
                        });
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(faint(sub)).wrap());
                    });
                let resp = r.response.interact(Sense::click());
                if resp.hovered() {
                    col.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    app.cfg.permission = p;
                    app.save_cfg();
                }
            }
        });
    });
    section(ui, l!("Interface", "Інтерфейс"), "");
    let mut changed = false;
    option_card(ui, |ui| {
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
        hairline(ui);
        row(ui, l!("Scale", "Масштаб"), l!("Size of the whole interface", "Розмір усього інтерфейсу"), |ui| {
            for (l, v) in [("130%", 1.3), ("115%", 1.15), ("100%", 1.0), ("90%", 0.9)] {
                if chip(ui, l, (app.cfg.ui.scale - v).abs() < 0.01).clicked() {
                    app.cfg.ui.scale = v;
                    app.save_cfg();
                }
            }
        });
        hairline(ui);
        changed |= setting_toggle_row(
            ui,
            l!("Show VRAM in the status bar", "Показувати VRAM у рядку стану"),
            l!("Full GPU, RAM and CPU details on hover", "Повні деталі GPU, RAM і CPU за наведенням"),
            &mut app.cfg.ui.status_monitor,
        );
        hairline(ui);
        changed |= setting_toggle_row(
            ui,
            l!("Open the “Plan” panel when the agent makes a plan", "Відкривати панель «План», коли агент складає план"),
            l!("Opens the right panel automatically when a plan appears", "Автоматично відкриває праву панель, коли з'являється план"),
            &mut app.cfg.ui.auto_panel,
        );
        hairline(ui);
        changed |= setting_toggle_row(
            ui,
            l!("Show the model's thinking (collapsed)", "Показувати хід міркувань моделі (згорнуто)"),
            l!("Displays collapsed reasoning blocks inside assistant replies", "Показує згорнуті блоки міркувань у відповідях асистента"),
            &mut app.cfg.ui.show_thinking,
        );
        hairline(ui);
        changed |= setting_toggle_row(
            ui,
            l!("Show speed (prefill & decode tok/s)", "Показувати швидкість (prefill і decode т/с)"),
            l!("Displays throughput metrics under each response", "Показує показники швидкості під кожною відповіддю"),
            &mut app.cfg.ui.show_speed,
        );
    });
    section(ui, l!("Startup", "Запуск"), "");
    option_card(ui, |ui| {
        changed |= setting_toggle_row(
            ui,
            l!("Find and connect a local AI at startup", "Шукати й підключати локальний ШІ при старті"),
            l!("Connects automatically if the current server does not respond", "Підключається автоматично, якщо поточний сервер не відповідає"),
            &mut app.cfg.ui.auto_connect,
        );
    });
    if changed {
        app.save_cfg();
    }
    section(ui, l!("Keyboard shortcuts", "Гарячі клавіші"), "");
    option_card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        let shortcuts = [
            ("Enter", l!("send", "надіслати")),
            ("Shift+Enter", l!("new line", "новий рядок")),
            ("Ctrl+Enter", l!("autonomous mode", "автономний режим")),
            ("Esc", l!("close menu / stop", "закрити меню / зупинити")),
            ("Ctrl+K", l!("command palette", "командна палітра")),
            ("Ctrl+F", l!("search in chat", "пошук у чаті")),
            ("Ctrl+T", l!("new session", "нова сесія")),
            ("Ctrl+,", l!("settings", "налаштування")),
        ];
        for (idx, (k, d)) in shortcuts.iter().enumerate() {
            if idx > 0 {
                hairline(ui);
            }
            row(ui, d, "", |ui| {
                kbd_badge(ui, k);
            });
        }
    });
}

fn norm_url(u: &str) -> String {
    u.trim().trim_end_matches('/').replace("://localhost", "://127.0.0.1")
}

fn is_local_url_ui(url: &str) -> bool {
    let u = url.to_lowercase();
    u.contains("127.0.0.1") || u.contains("localhost") || u.contains("[::1]")
}

fn empty_provider_draft() -> ProviderProfile {
    ProviderProfile {
        name: String::new(),
        base_url: String::new(),
        api_key: String::new(),
        model: String::new(),
        ctx_tokens: 131072,
        curated_models: Vec::new(),
    }
}

fn status_pill(ui: &mut egui::Ui, text: &str, col: Color32) {
    let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 24);
    egui::Frame::none()
        .fill(fill)
        .stroke(Stroke::new(1.0, col.linear_multiply(0.45)))
        .rounding(99.0)
        .inner_margin(Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(col));
        });
}

fn current_provider_display_name(app: &DamaskApp) -> String {
    let cur = norm_url(&app.cfg.api.base_url);
    if let Some(p) = crate::config::default_provider_presets()
        .into_iter()
        .find(|p| norm_url(&p.base_url) == cur)
    {
        return p.name;
    }
    let s = app.server_name();
    if s.is_empty() { "Custom".into() } else { s }
}

fn save_provider_form(app: &mut DamaskApp, activate: bool) {
    let mut prof = app.ui.prov_draft.clone();
    prof.name = prof.name.trim().to_string();
    prof.base_url = prof.base_url.trim().to_string();
    prof.api_key = prof.api_key.trim().to_string();
    prof.model = prof.model.trim().to_string();
    if prof.ctx_tokens == 0 {
        prof.ctx_tokens = 131072;
    }
    let name = prof.name.clone();
    if let Some(i) = app.ui.prov_edit.filter(|&i| i < app.cfg.providers.len()) {
        app.cfg.providers[i] = prof.clone();
    } else {
        app.cfg.providers.push(prof.clone());
    }
    app.ui.prov_edit = None;
    app.ui.prov_form_open = false;
    app.ui.prov_draft = empty_provider_draft();
    if activate {
        apply_provider_profile(app, &prof, true);
    } else {
        app.save_cfg();
        app.toast(lf!("Provider saved: {name}", "Провайдер збережено: {name}"));
    }
}

/// Застосувати профіль або пресет провайдера (URL, ключ якщо непорожній, контекст, модель) і завантажити /models.
fn apply_provider_profile(app: &mut DamaskApp, p: &ProviderProfile, apply_key: bool) {
    app.cfg.api.base_url = p.base_url.clone();
    if apply_key {
        app.cfg.api.api_key = p.api_key.clone();
    }
    if p.ctx_tokens > 0 {
        app.cfg.api.ctx_tokens = p.ctx_tokens;
    }
    if !p.model.trim().is_empty() {
        app.active_mut().model = p.model.clone();
    }
    app.save_cfg();
    app.fetch_models();
    app.toast(lf!("Provider: {}", "Провайдер: {}", p.name));
}

/// Знайти рекомендовані моделі для поточного base_url (з пресетів або збережених профілів).
fn curated_models_for_current(app: &DamaskApp) -> Vec<String> {
    let cur = norm_url(&app.cfg.api.base_url);
    for p in &app.cfg.providers {
        if norm_url(&p.base_url) == cur && !p.curated_models.is_empty() {
            return p.curated_models.clone();
        }
    }
    for p in crate::config::default_provider_presets() {
        if norm_url(&p.base_url) == cur && !p.curated_models.is_empty() {
            return p.curated_models;
        }
    }
    Vec::new()
}

/// Об'єднати живі та рекомендовані моделі без дублікатів і відфільтрувати за пошуковим запитом.
fn collect_connect_models(live: &[String], curated: &[String], query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for m in live.iter().chain(curated.iter()) {
        let trimmed = m.trim();
        if trimmed.is_empty() || out.iter().any(|x| x == trimmed) {
            continue;
        }
        if q.is_empty() || trimmed.to_lowercase().contains(&q) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Знайти вже збережений API-ключ для того ж базового URL.
fn find_saved_key_for_url(app: &DamaskApp, url: &str) -> String {
    let target = norm_url(url);
    if target.is_empty() {
        return String::new();
    }
    if norm_url(&app.cfg.api.base_url) == target && !app.cfg.api.api_key.trim().is_empty() {
        return app.cfg.api.api_key.clone();
    }
    for p in &app.cfg.providers {
        if norm_url(&p.base_url) == target && !p.api_key.trim().is_empty() {
            return p.api_key.clone();
        }
    }
    String::new()
}

/// Заповнити чернетку модалки «Підключення до ШІ» з поточного активного стану.
fn sync_connect_draft_from_active(app: &mut DamaskApp) {
    let curated = curated_models_for_current(app);
    app.ui.connect_draft = ProviderProfile {
        name: current_provider_display_name(app),
        base_url: app.cfg.api.base_url.clone(),
        api_key: app.cfg.api.api_key.clone(),
        model: app.active().model.clone(),
        ctx_tokens: if app.cfg.api.ctx_tokens > 0 { app.cfg.api.ctx_tokens } else { 131072 },
        curated_models: curated,
    };
}

/// Підставити пресет у чернетку підключення без перезапису активної сесії.
fn load_preset_into_connect_draft(app: &mut DamaskApp, p: &ProviderProfile) {
    let saved_key = find_saved_key_for_url(app, &p.base_url);
    let same_url = norm_url(&app.ui.connect_draft.base_url) == norm_url(&p.base_url);
    let kept_model = if !p.model.trim().is_empty() {
        p.model.clone()
    } else if same_url && !app.ui.connect_draft.model.trim().is_empty() {
        app.ui.connect_draft.model.clone()
    } else {
        p.curated_models.first().cloned().unwrap_or_default()
    };
    app.ui.connect_draft = ProviderProfile {
        name: p.name.clone(),
        base_url: p.base_url.clone(),
        api_key: if !saved_key.is_empty() {
            saved_key
        } else if same_url {
            app.ui.connect_draft.api_key.clone()
        } else {
            String::new()
        },
        model: kept_model,
        ctx_tokens: if p.ctx_tokens > 0 { p.ctx_tokens } else { 131072 },
        curated_models: p.curated_models.clone(),
    };
}

/// Вивести компактну 2-колонкову сітку моделей поточного підключення; повертає обрану модель.
fn model_picker_grid(ui: &mut egui::Ui, models: &[String], cur_model: &str) -> Option<String> {
    let mut picked: Option<String> = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        for chunk in models.chunks(2) {
            ui.columns(2, |cols| {
                for (col_idx, m) in chunk.iter().enumerate() {
                    let ui = &mut cols[col_idx];
                    let active = m == cur_model;
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        let fill = if active {
                            ACC_SOFT
                        } else if resp.hovered() {
                            HOVER
                        } else {
                            CARD
                        };
                        let stroke = if active { Stroke::new(1.0, ACC) } else { Stroke::new(1.0, LINE_SOFT) };
                        p.rect(rect, 8.0, fill, stroke);
                        if active {
                            let cg = p.layout_no_wrap("✓".into(), egui::FontId::proportional(12.0), GREEN);
                            p.galley(egui::pos2(rect.right() - 10.0 - cg.size().x, rect.center().y - cg.size().y * 0.5), cg, GREEN);
                        }
                        let max_lbl_w = (rect.width() - if active { 34.0 } else { 20.0 }).max(20.0);
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap = egui::text::TextWrapping::truncate_at_width(max_lbl_w);
                        job.append(
                            m,
                            0.0,
                            egui::TextFormat {
                                font_id: egui::FontId::monospace(12.0),
                                color: if active { TX } else { DIM },
                                ..Default::default()
                            },
                        );
                        let mg = p.layout_job(job);
                        p.galley(egui::pos2(rect.left() + 10.0, rect.center().y - mg.size().y * 0.5), mg, TX);
                    }
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.on_hover_text(m).clicked() {
                        picked = Some(m.clone());
                    }
                }
            });
        }
    });
    picked
}

/// Спільна форма налаштування чернетки підключення (для «Хмарні API» та «Вручну»). Повертає true якщо потрібно закрити модалку.
fn connect_draft_form(app: &mut DamaskApp, ui: &mut egui::Ui, cloud_mode: bool, id_salt: &str) -> bool {
    let mut should_close = false;
    let mut do_connect = false;
    let mut do_save_and_connect = false;

    option_card(ui, |ui| {
        let field_w = (ui.available_width() - 122.0).max(200.0);
        egui::Grid::new(id_salt).num_columns(2).spacing(Vec2::new(12.0, 8.0)).show(ui, |ui| {
            ui.label(dim("Base URL"));
            styled_input(ui, &mut app.ui.connect_draft.base_url, "https://api.openai.com/v1", field_w, false);
            ui.end_row();

            ui.label(dim(if cloud_mode { l!("API key", "API-ключ") } else { l!("API key (optional)", "API-ключ (опц.)") }));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                styled_input(
                    ui,
                    &mut app.ui.connect_draft.api_key,
                    if cloud_mode { l!("sk-...", "sk-...") } else { l!("empty for local servers", "порожньо для локальних") },
                    (field_w - 30.0).max(140.0),
                    !app.ui.connect_show_key,
                );
                let eye = if app.ui.connect_show_key { "🙈" } else { "👁" };
                let tip = if app.ui.connect_show_key { l!("Hide key", "Сховати ключ") } else { l!("Show key", "Показати ключ") };
                if icon(ui, eye, tip).clicked() {
                    app.ui.connect_show_key = !app.ui.connect_show_key;
                }
            });
            ui.end_row();

            ui.label(dim(l!("Model", "Модель")));
            styled_input(ui, &mut app.ui.connect_draft.model, l!("model id (e.g. gpt-4.1)", "назва моделі (напр. gpt-4.1)"), field_w, false);
            ui.end_row();
        });

        if !app.ui.connect_draft.curated_models.is_empty() {
            ui.add_space(4.0);
            ui.label(faint(l!("Recommended models", "Рекомендовані моделі")));
            let mut pick_m: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for m in &app.ui.connect_draft.curated_models {
                    let on = app.ui.connect_draft.model.trim() == m.as_str();
                    if chip(ui, m, on).clicked() {
                        pick_m = Some(m.clone());
                    }
                }
            });
            if let Some(m) = pick_m {
                app.ui.connect_draft.model = m;
            }
        }

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            ui.label(dim(l!("Context window", "Вікно контексту")));
            for tok in [16_384u32, 32_768, 65_536, 131_072, 262_144] {
                let on = app.ui.connect_draft.ctx_tokens == tok;
                if chip(ui, fmt_tokens(tok), on).clicked() {
                    app.ui.connect_draft.ctx_tokens = tok;
                }
            }
        });

        let url_trimmed = app.ui.connect_draft.base_url.trim();
        let is_cloud = !url_trimmed.is_empty() && !crate::openai::is_local_url(url_trimmed);
        if cloud_mode && is_cloud && app.ui.connect_draft.api_key.trim().is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(l!(
                "⚠ Enter an API key — most cloud providers require authentication.",
                "⚠ Введи API-ключ — більшість хмарних провайдерів вимагають авторизацію."
            )).size(11.5).color(YELLOW));
        }

        ui.add_space(6.0);
        let valid = !url_trimmed.is_empty();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(valid, |ui| {
                if primary(ui, l!("✓ Connect", "✓ Підключити")).clicked() {
                    do_connect = true;
                }
                if chip(ui, l!("+ Save provider & connect", "+ Зберегти провайдер і підключити"), false).clicked() {
                    do_save_and_connect = true;
                }
            });
        });
    });

    if do_connect || do_save_and_connect {
        let mut prof = app.ui.connect_draft.clone();
        prof.base_url = prof.base_url.trim().to_string();
        prof.api_key = prof.api_key.trim().to_string();
        prof.model = prof.model.trim().to_string();
        if prof.ctx_tokens == 0 {
            prof.ctx_tokens = 131072;
        }
        if prof.name.trim().is_empty() {
            let norm = norm_url(&prof.base_url);
            prof.name = crate::config::default_provider_presets()
                .into_iter()
                .find(|p| norm_url(&p.base_url) == norm)
                .map(|p| p.name)
                .unwrap_or_else(|| {
                    prof.base_url
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .split('/')
                        .next()
                        .unwrap_or("Custom")
                        .to_string()
                });
        }
        if do_save_and_connect {
            let norm = norm_url(&prof.base_url);
            if let Some(existing) = app.cfg.providers.iter_mut().find(|x| norm_url(&x.base_url) == norm || x.name == prof.name) {
                *existing = prof.clone();
            } else {
                app.cfg.providers.push(prof.clone());
            }
        }
        apply_provider_profile(app, &prof, true);
        should_close = true;
    }

    should_close
}

fn page_connection(app: &mut DamaskApp, ui: &mut egui::Ui) {
    // Section 1 — Active Model
    section_at(
        ui,
        l!("Active model", "Активна модель"),
        l!(
            "The harness works with any OpenAI-compatible server: Damask Engine, PolyStrata, llama.cpp, Ollama, LM Studio, vLLM, or cloud providers.",
            "Харнес працює з будь-яким OpenAI-сумісним сервером: Damask Engine, PolyStrata, llama.cpp, Ollama, LM Studio, vLLM або хмарними провайдерами."
        ),
        true,
    );
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE))
        .rounding(10.0)
        .inner_margin(Margin::symmetric(16.0, 12.0))
        .show(ui, |ui| {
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
                status_pill(ui, &fmt_tokens(app.cfg.api.ctx_tokens), DIM);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, l!("Change…", "Змінити…")).clicked() {
                        app.ui.connect = true;
                        app.discover(false);
                    }
                });
            });
        });

    // Section 2 — Connected Providers
    section(
        ui,
        l!("🔌 Connected providers", "🔌 Підключені провайдери"),
        l!(
            "Add several cloud or local providers here — use them in Chat and Orchestra.",
            "Додай кілька хмарних або локальних провайдерів — вони одразу доступні в чаті й Оркестраторі."
        ),
    );
    ui.horizontal(|ui| {
        let count_lbl = lf!("{} configured", "{} налаштовано", app.cfg.providers.len());
        status_pill(ui, &count_lbl, if app.cfg.providers.is_empty() { DIM } else { ACC });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let adding_new = app.ui.prov_form_open && app.ui.prov_edit.is_none();
            let add_clicked = if adding_new {
                chip(ui, l!("+ Add provider", "+ Додати провайдер"), true).clicked()
            } else {
                primary(ui, l!("+ Add provider", "+ Додати провайдер")).clicked()
            };
            if add_clicked {
                if adding_new {
                    app.ui.prov_form_open = false;
                } else {
                    if app.ui.prov_edit.is_some() {
                        app.ui.prov_draft = empty_provider_draft();
                        app.ui.prov_edit = None;
                    }
                    app.ui.prov_form_open = true;
                }
            }
            if chip(ui, l!("+ Save current", "+ Зберегти поточний"), false)
                .on_hover_text(l!(
                    "Save the currently active server, key, and model as a provider",
                    "Зберегти поточний сервер, ключ і модель як провайдер"
                ))
                .clicked()
            {
                let name = current_provider_display_name(app);
                let prof = ProviderProfile {
                    name: name.clone(),
                    base_url: app.cfg.api.base_url.clone(),
                    api_key: app.cfg.api.api_key.clone(),
                    model: app.active().model.clone(),
                    ctx_tokens: app.cfg.api.ctx_tokens,
                    curated_models: curated_models_for_current(app),
                };
                if let Some(existing) = app.cfg.providers.iter_mut().find(|x| x.name == name) {
                    *existing = prof;
                } else {
                    app.cfg.providers.push(prof);
                }
                app.save_cfg();
                app.toast(lf!("Provider saved: {name}", "Провайдер збережено: {name}"));
            }
        });
    });

    if app.ui.prov_form_open {
        ui.add_space(8.0);
        let mut cancel_form = false;
        let mut do_save = false;
        let mut do_save_activate = false;
        option_card(ui, |ui| {
            ui.horizontal(|ui| {
                let title = if app.ui.prov_edit.is_some() {
                    l!("Edit provider", "Редагувати провайдер")
                } else {
                    l!("Add provider", "Додати провайдер")
                };
                ui.label(bold(title, 13.5));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon(ui, "✕", l!("Close", "Закрити")).clicked() {
                        cancel_form = true;
                    }
                });
            });

            ui.label(faint(l!("1-click templates", "Шаблони в 1 клік")));
            let draft_url = norm_url(&app.ui.prov_draft.base_url);
            let mut picked_preset: Option<ProviderProfile> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for p in crate::config::default_provider_presets() {
                    let on = !draft_url.is_empty() && norm_url(&p.base_url) == draft_url;
                    if chip(ui, &p.name, on)
                        .on_hover_text(format!("{}\nctx: {}", p.base_url, fmt_tokens(p.ctx_tokens)))
                        .clicked()
                    {
                        picked_preset = Some(p);
                    }
                }
            });
            if let Some(p) = picked_preset {
                let same_url = norm_url(&app.ui.prov_draft.base_url) == norm_url(&p.base_url);
                let prev_key = if same_url {
                    std::mem::take(&mut app.ui.prov_draft.api_key)
                } else {
                    String::new()
                };
                let prev_model = if same_url {
                    std::mem::take(&mut app.ui.prov_draft.model)
                } else {
                    String::new()
                };
                app.ui.prov_draft.name = p.name;
                app.ui.prov_draft.base_url = p.base_url;
                app.ui.prov_draft.ctx_tokens = p.ctx_tokens;
                app.ui.prov_draft.curated_models = p.curated_models;
                app.ui.prov_draft.api_key = prev_key;
                app.ui.prov_draft.model = if !p.model.is_empty() {
                    p.model
                } else if !prev_model.is_empty() {
                    prev_model
                } else {
                    String::new()
                };
            }

            hairline(ui);
            let input_w = 460.0_f32.min((ui.available_width() - 130.0).max(220.0));
            egui::Grid::new("prov_form_grid")
                .num_columns(2)
                .spacing(Vec2::new(12.0, 8.0))
                .show(ui, |ui| {
                    ui.label(dim(l!("Name", "Назва")));
                    styled_input(
                        ui,
                        &mut app.ui.prov_draft.name,
                        l!("e.g. OpenRouter, My Ollama", "напр. OpenRouter, Мій Ollama"),
                        input_w,
                        false,
                    );
                    ui.end_row();

                    ui.label(dim("Base URL"));
                    styled_input(ui, &mut app.ui.prov_draft.base_url, "https://api.openai.com/v1", input_w, false);
                    ui.end_row();

                    ui.label(dim(l!("API Key", "API-ключ")));
                    styled_input(
                        ui,
                        &mut app.ui.prov_draft.api_key,
                        l!("sk-… (empty for local servers)", "sk-… (порожньо для локальних)"),
                        input_w,
                        true,
                    );
                    ui.end_row();

                    ui.label(dim(l!("Default model", "Модель за замовч.")));
                    styled_input(
                        ui,
                        &mut app.ui.prov_draft.model,
                        l!("optional (e.g. gpt-4.1)", "необов'язково (напр. gpt-4.1)"),
                        input_w,
                        false,
                    );
                    ui.end_row();
                });

            if !app.ui.prov_draft.curated_models.is_empty() {
                ui.label(faint(l!("Quick-pick models", "Швидкий вибір моделі")));
                let mut picked_m: Option<String> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for m in &app.ui.prov_draft.curated_models {
                        let on = *m == app.ui.prov_draft.model;
                        if chip(ui, m, on).clicked() {
                            picked_m = Some(m.clone());
                        }
                    }
                });
                if let Some(m) = picked_m {
                    app.ui.prov_draft.model = m;
                }
            }

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                ui.label(dim(l!("Context window", "Вікно контексту")));
                for (lbl, v) in [("16k", 16384), ("32k", 32768), ("64k", 65536), ("128k", 131072), ("256k", 262144)] {
                    if chip(ui, lbl, app.ui.prov_draft.ctx_tokens == v).clicked() {
                        app.ui.prov_draft.ctx_tokens = v;
                    }
                }
            });

            let can_save = !app.ui.prov_draft.name.trim().is_empty() && !app.ui.prov_draft.base_url.trim().is_empty();
            ui.horizontal(|ui| {
                ui.add_enabled_ui(can_save, |ui| {
                    if primary(ui, l!("✓ Save provider", "✓ Зберегти провайдер")).clicked() {
                        do_save = true;
                    }
                    if chip(ui, l!("✓ Save & Activate", "✓ Зберегти й активувати"), false).clicked() {
                        do_save_activate = true;
                    }
                });
                if chip(ui, l!("Cancel", "Скасувати"), false).clicked() {
                    cancel_form = true;
                }
            });
        });

        if cancel_form {
            app.ui.prov_form_open = false;
            app.ui.prov_edit = None;
            app.ui.prov_draft = empty_provider_draft();
        } else if do_save {
            save_provider_form(app, false);
        } else if do_save_activate {
            save_provider_form(app, true);
        }
    }

    ui.add_space(8.0);
    if app.cfg.providers.is_empty() {
        option_card(ui, |ui| {
            ui.label(bold(l!("No providers connected yet", "Провайдери ще не додані"), 13.0));
            ui.add(
                egui::Label::new(dim(l!(
                    "Saved providers appear directly inside Chat and Orchestra (for the orchestrator and workers).",
                    "Збережені провайдери одразу з'являються в Чаті та в Оркестраторі (для оркестратора й воркерів)."
                )))
                .wrap(),
            );
            if primary(ui, l!("+ Add first provider", "+ Додати перший провайдер")).clicked() {
                app.ui.prov_edit = None;
                app.ui.prov_draft = empty_provider_draft();
                app.ui.prov_form_open = true;
            }
        });
    } else {
        let cur_url = norm_url(&app.cfg.api.base_url);
        let cur_model = app.active().model.clone();
        let mut use_idx: Option<usize> = None;
        let mut edit_idx: Option<usize> = None;
        let mut del_idx: Option<usize> = None;
        for (i, p) in app.cfg.providers.iter().enumerate() {
            let active = norm_url(&p.base_url) == cur_url && (p.model.is_empty() || p.model == cur_model);
            egui::Frame::none()
                .fill(CARD)
                .stroke(Stroke::new(1.0, if active { ACC } else { LINE_SOFT }))
                .rounding(10.0)
                .inner_margin(Margin::symmetric(16.0, 12.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(bold(&p.name, 13.0));
                        if !p.api_key.trim().is_empty() {
                            status_pill(ui, l!("🔑 API key", "🔑 API-ключ"), GREEN);
                        } else if is_local_url_ui(&p.base_url) {
                            status_pill(ui, l!("🖥 Local", "🖥 Локальний"), BLUE);
                        } else {
                            status_pill(ui, l!("⚠ Key missing", "⚠ Немає ключа"), YELLOW);
                        }
                        status_pill(ui, &fmt_tokens(p.ctx_tokens), DIM);
                        if active {
                            status_pill(ui, l!("✓ Active", "✓ Активний"), GREEN);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon(ui, "🗑", l!("Delete provider", "Видалити провайдер")).clicked() {
                                del_idx = Some(i);
                            }
                            if icon(ui, "✎", l!("Edit provider", "Редагувати провайдер")).clicked() {
                                edit_idx = Some(i);
                            }
                            if chip(ui, l!("Use", "Обрати"), active).clicked() {
                                use_idx = Some(i);
                            }
                        });
                    });
                    let sub = if p.model.trim().is_empty() {
                        p.base_url.clone()
                    } else {
                        format!("{} · {}", p.model, p.base_url)
                    };
                    ui.label(faint(sub));
                });
            ui.add_space(6.0);
        }
        if let Some(i) = del_idx {
            app.cfg.providers.remove(i);
            if app.ui.prov_edit == Some(i) {
                app.ui.prov_edit = None;
                app.ui.prov_form_open = false;
                app.ui.prov_draft = empty_provider_draft();
            } else if let Some(e) = app.ui.prov_edit {
                if e > i {
                    app.ui.prov_edit = Some(e - 1);
                }
            }
            app.save_cfg();
        }
        if let Some(i) = edit_idx {
            if let Some(p) = app.cfg.providers.get(i).cloned() {
                app.ui.prov_draft = p;
                app.ui.prov_edit = Some(i);
                app.ui.prov_form_open = true;
            }
        }
        if let Some(i) = use_idx {
            if let Some(prof) = app.cfg.providers.get(i).cloned() {
                apply_provider_profile(app, &prof, true);
            }
        }
    }

    // Section 3 — Advanced settings
    ui.add_space(6.0);
    hairline(ui);
    expert(ui, "exp_conn", |ui| {
        egui::Grid::new("api").num_columns(2).spacing(Vec2::new(12.0, 8.0)).show(ui, |ui| {
            ui.label(dim(l!("API address", "Адреса API")));
            styled_input(ui, &mut app.cfg.api.base_url, "http://127.0.0.1:8080/v1", 330.0, false);
            ui.end_row();
            ui.label(dim(l!("API key", "API-ключ")));
            styled_input(ui, &mut app.cfg.api.api_key, l!("empty for local servers", "порожньо для локальних"), 330.0, true);
            ui.end_row();
            ui.label(dim(l!("Model name", "Назва моделі")));
            styled_input(ui, &mut app.active_mut().model, "", 330.0, false);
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
        hairline(ui);
        row(ui, l!("Context window", "Вікно контексту"), l!("Must match the server's -c. Compaction starts at 75%.", "Має збігатися з -c сервера. Стиснення починається на 75%."), |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.api.ctx_tokens).range(2048..=1_048_576).speed(256));
            for (l, v) in [("256k", 262144), ("128k", 131072), ("64k", 65536), ("32k", 32768), ("16k", 16384)] {
                if chip(ui, l, app.cfg.api.ctx_tokens == v).clicked() {
                    app.cfg.api.ctx_tokens = v;
                }
            }
        });
        hairline(ui);
        row(ui, l!("Response limit", "Ліміт відповіді"), l!("Maximum tokens in a single model response", "Максимум токенів однієї відповіді моделі"), |ui| {
            ui.add(egui::DragValue::new(&mut app.cfg.api.max_out_tokens).range(256..=32768).speed(64).suffix(l!(" tok", " ток.")));
        });
        hairline(ui);
        row(ui, l!("Temperature", "Температура"), l!("Lower is more precise and stable (0.1–0.3 for code)", "Нижче — точніше й стабільніше (для коду 0.1–0.3)"), |ui| {
            ui.add(egui::Slider::new(&mut app.cfg.api.temperature, 0.0..=1.2).step_by(0.05));
        });
    });
}

fn parse_kv_lines(raw: &str, sep: char) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once(sep) {
            let k = k.trim();
            if !k.is_empty() {
                map.insert(k.to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn format_kv_lines(map: &BTreeMap<String, String>, sep: &str) -> String {
    map.iter().map(|(k, v)| format!("{k}{sep}{v}")).collect::<Vec<_>>().join("\n")
}

fn format_cli_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.contains(char::is_whitespace) || a.contains('"') {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn clear_mcp_form(ui_state: &mut super::UiState) {
    ui_state.mcp_edit = None;
    ui_state.new_mcp = Default::default();
    ui_state.mcp_url.clear();
    ui_state.mcp_env.clear();
    ui_state.mcp_cwd.clear();
    ui_state.mcp_headers.clear();
    ui_state.mcp_http_mode = false;
}

fn import_mcp_from_path(app: &mut DamaskApp, path: &std::path::Path) {
    match std::fs::read_to_string(path) {
        Ok(raw) => match crate::mcp::import_mcp_json(&raw) {
            Ok(list) => {
                let mut added = 0usize;
                for srv in list {
                    if let Some(existing) = app.cfg.mcp_servers.iter_mut().find(|s| s.name == srv.name) {
                        *existing = srv;
                    } else {
                        app.cfg.mcp_servers.push(srv);
                    }
                    added += 1;
                }
                app.save_cfg();
                app.sync_mcp();
                app.toast(lf!("Imported {added} MCP server(s)", "Імпортовано {added} MCP-сервер(ів)"));
            }
            Err(e) => app.toast(lf!("Import error: {e}", "Помилка імпорту: {e}")),
        },
        Err(e) => app.toast(lf!("Failed to read file: {e}", "Не вдалося прочитати файл: {e}")),
    }
}

fn page_agent(app: &mut DamaskApp, ui: &mut egui::Ui) {
    section_at(ui, l!("Tools", "Інструменти"), l!("Always built in: bash, read, write, edit, ls, grep, glob, todo, screenshot, show_image.", "Вбудовані завжди: bash, read, write, edit, ls, grep, glob, todo, screenshot, show_image."), true);
    option_card(ui, |ui| {
        if setting_toggle_row(
            ui,
            l!("🌐 Web search & smart fetch (web_search, fetch)", "🌐 Веб-пошук і розумний fetch (web_search, fetch)"),
            l!("Zero API keys: ~300 tok DuckDuckGo search + clean Markdown fetch with query filter & Jina fallback", "Без API-ключів: пошук ~300 ток + чистий Markdown fetch із query-фільтром та Jina fallback"),
            &mut app.cfg.web_tool,
        ) {
            app.save_cfg();
        }
    });

    section(ui, l!("MCP servers", "MCP-сервери"), l!("External tools over stdio or Streamable HTTP. Connected once and kept alive between requests.", "Зовнішні інструменти через stdio або Streamable HTTP. Підключаються один раз і живуть між запитами."));

    // Пресети MCP в 1 клік
    ui.label(faint(l!("Quick presets (click to add)", "Швидкі пресети (клік — додати)")));
    let mut preset_add: Option<McpServer> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(7.0, 7.0);
        for (label, desc, srv) in crate::mcp::default_mcp_presets() {
            let exists = app.cfg.mcp_servers.iter().any(|s| s.name == srv.name);
            if chip(ui, format!("+ {label}"), exists).on_hover_text(desc).clicked() {
                preset_add = Some(srv);
            }
        }
    });
    if let Some(srv) = preset_add {
        let name = srv.name.clone();
        if !app.cfg.mcp_servers.iter().any(|s| s.name == name) {
            app.cfg.mcp_servers.push(srv);
            app.save_cfg();
            app.sync_mcp();
            app.toast(lf!("Added MCP preset: {name}", "Додано MCP-пресет: {name}"));
        } else {
            app.toast(lf!("MCP server '{name}' already exists", "MCP-сервер '{name}' уже існує"));
        }
    }

    // Імпорт JSON
    ui.add_space(4.0);
    let gemini_cfg = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| std::path::PathBuf::from(h).join(".gemini").join("config").join("mcp_config.json"))
        .filter(|p| p.is_file());
    ui.horizontal_wrapped(|ui| {
        if let Some(gp) = &gemini_cfg {
            if chip(ui, l!("📥 Import ~/.gemini/config/mcp_config.json", "📥 Імпорт ~/.gemini/config/mcp_config.json"), false)
                .on_hover_text(gp.display().to_string())
                .clicked()
            {
                import_mcp_from_path(app, gp);
            }
        }
        if chip(ui, l!("📂 Import MCP JSON…", "📂 Імпорт MCP JSON…"), false)
            .on_hover_text(l!("Import Claude / VS Code / Cursor / Gemini mcpServers JSON", "Імпорт JSON у форматі Claude / VS Code / Cursor / Gemini mcpServers"))
            .clicked()
        {
            if let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                import_mcp_from_path(app, &path);
            }
        }
    });

    ui.add_space(6.0);
    // Картки серверів
    let mut remove: Option<usize> = None;
    let mut edit_idx: Option<usize> = None;
    let mut restart_name: Option<String> = None;
    let mut mcp_changed = false;

    for (i, s) in app.cfg.mcp_servers.iter_mut().enumerate() {
        let st = app.mcp_status.iter().find(|m| m.name == s.name).cloned();
        let is_http = !s.url.trim().is_empty();
        let connected = s.enabled && st.as_ref().map(|m| m.tools > 0 && m.error.is_none()).unwrap_or(false);
        let has_err = s.enabled && st.as_ref().and_then(|m| m.error.as_ref()).is_some();
        let dot_col = if !s.enabled {
            FAINT
        } else if connected {
            GREEN
        } else if has_err {
            RED
        } else {
            YELLOW
        };

        egui::Frame::none()
            .fill(CARD)
            .stroke(Stroke::new(1.0, if app.ui.mcp_edit == Some(i) { ACC } else { LINE_SOFT }))
            .rounding(10.0)
            .inner_margin(Margin::symmetric(14.0, 12.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if toggle_switch(ui, &mut s.enabled).changed() {
                        mcp_changed = true;
                    }
                    led_color(ui, dot_col);
                    let tip = if is_http { s.url.clone() } else { format!("{} {}", s.command, s.args.join(" ")) };
                    ui.label(bold(&s.name, 12.5)).on_hover_text(tip);
                    let badge = if is_http { "http" } else { "stdio" };
                    ui.label(RichText::new(badge).monospace().size(10.5).color(if is_http { BLUE } else { DIM }));
                    if let Some(m) = &st {
                        if m.tools > 0 {
                            ui.label(faint(lf!(
                                "{}/{} tools · ~{} tok",
                                "{}/{} тулів · ~{} ток",
                                m.enabled_tools,
                                m.tools,
                                fmt_tokens(m.approx_tokens)
                            )));
                        } else if let Some(err) = &m.error {
                            ui.label(RichText::new(short(err, 42)).size(11.0).color(RED)).on_hover_text(err);
                        } else if s.enabled {
                            ui.label(faint(l!("connecting…", "підключення…")));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon(ui, "🗑", l!("Delete", "Видалити")).clicked() {
                            remove = Some(i);
                        }
                        if icon(ui, "✎", l!("Edit", "Редагувати")).clicked() {
                            edit_idx = Some(i);
                        }
                        if icon(ui, "⟳", l!("Restart server", "Перезапустити сервер")).clicked() {
                            restart_name = Some(s.name.clone());
                        }
                    });
                });

                if let Some(m) = &st {
                    if !m.tool_names.is_empty() {
                        egui::CollapsingHeader::new(RichText::new(lf!("Tools ({}/{})", "Інструменти ({}/{})", m.enabled_tools, m.tools)).size(11.5).color(DIM))
                            .id_salt(("mcp_tools", i, &s.name))
                            .default_open(false)
                            .show(ui, |ui| {
                                for (tname, tdesc, ttok) in &m.tool_names {
                                    let mut on = !s.disabled_tools.iter().any(|d| d == tname);
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut on, "").changed() {
                                            if on {
                                                s.disabled_tools.retain(|d| d != tname);
                                            } else if !s.disabled_tools.iter().any(|d| d == tname) {
                                                s.disabled_tools.push(tname.clone());
                                            }
                                            mcp_changed = true;
                                        }
                                        let r = ui.label(RichText::new(tname).monospace().size(11.5).color(if on { TX } else { FAINT }));
                                        if !tdesc.is_empty() {
                                            r.on_hover_text(tdesc);
                                        }
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(faint(format!("~{ttok} tok")));
                                        });
                                    });
                                }
                            });
                    }
                    if !m.logs.is_empty() {
                        egui::CollapsingHeader::new(RichText::new(lf!("Logs ({})", "Логи ({})", m.logs.len())).size(11.5).color(DIM))
                            .id_salt(("mcp_logs", i, &s.name))
                            .default_open(false)
                            .show(ui, |ui| {
                                egui::Frame::none().fill(CODE_BG).rounding(8.0).inner_margin(Margin::same(6.0)).show(ui, |ui| {
                                    egui::ScrollArea::vertical().id_salt(("mcp_log_sc", i)).max_height(140.0).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        let joined = m.logs.join("\n");
                                        ui.add(egui::Label::new(RichText::new(joined).monospace().size(11.0).color(DIM)).selectable(true).wrap());
                                    });
                                });
                            });
                    }
                }
            });
        ui.add_space(8.0);
    }

    if let Some(i) = edit_idx {
        if let Some(s) = app.cfg.mcp_servers.get(i).cloned() {
            app.ui.mcp_edit = Some(i);
            app.ui.mcp_http_mode = !s.url.trim().is_empty();
            app.ui.new_mcp = (s.name, s.command, format_cli_args(&s.args));
            app.ui.mcp_url = s.url;
            app.ui.mcp_cwd = s.cwd.unwrap_or_default();
            app.ui.mcp_env = format_kv_lines(&s.env, "=");
            app.ui.mcp_headers = format_kv_lines(&s.headers, ": ");
        }
    }
    if let Some(i) = remove {
        if app.ui.mcp_edit == Some(i) {
            clear_mcp_form(&mut app.ui);
        } else if let Some(ed) = app.ui.mcp_edit {
            if ed > i {
                app.ui.mcp_edit = Some(ed - 1);
            }
        }
        app.cfg.mcp_servers.remove(i);
        mcp_changed = true;
    }
    if let Some(name) = restart_name {
        app.restart_mcp(name);
    }
    if mcp_changed {
        app.save_cfg();
        app.sync_mcp();
    }

    // Форма додавання / редагування MCP-сервера
    ui.add_space(4.0);
    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(12.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let editing = app.ui.mcp_edit.is_some();
        ui.horizontal(|ui| {
            ui.label(bold(
                if editing { l!("Edit MCP server", "Редагувати MCP-сервер") } else { l!("Add MCP server", "Додати MCP-сервер") },
                12.5,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chip(ui, "HTTP", app.ui.mcp_http_mode).clicked() {
                    app.ui.mcp_http_mode = true;
                }
                if chip(ui, "stdio", !app.ui.mcp_http_mode).clicked() {
                    app.ui.mcp_http_mode = false;
                }
            });
        });
        ui.add_space(4.0);
        egui::Grid::new("mcp_form").num_columns(2).spacing(Vec2::new(12.0, 8.0)).show(ui, |ui| {
            ui.label(dim(l!("Name", "Ім'я")));
            styled_input(ui, &mut app.ui.new_mcp.0, "playwright", 460.0, false);
            ui.end_row();
            if app.ui.mcp_http_mode {
                ui.label(dim("URL"));
                styled_input(ui, &mut app.ui.mcp_url, "https://mcp.example.com/mcp", 460.0, false);
                ui.end_row();
                ui.label(dim(l!("Headers", "Заголовки")));
                ui.add(egui::TextEdit::multiline(&mut app.ui.mcp_headers).desired_rows(2).desired_width(460.0).hint_text("Authorization: Bearer ..."));
                ui.end_row();
            } else {
                ui.label(dim(l!("Command", "Команда")));
                styled_input(ui, &mut app.ui.new_mcp.1, "npx", 460.0, false);
                ui.end_row();
                ui.label(dim(l!("Arguments", "Аргументи")));
                styled_input(ui, &mut app.ui.new_mcp.2, "-y @playwright/mcp@latest", 460.0, false);
                ui.end_row();
                ui.label(dim(l!("Working dir", "Робоча папка")));
                styled_input(ui, &mut app.ui.mcp_cwd, l!("optional", "необов'язково"), 460.0, false);
                ui.end_row();
                ui.label(dim(l!("Env (KEY=VAL)", "Env (KEY=VAL)")));
                ui.add(egui::TextEdit::multiline(&mut app.ui.mcp_env).desired_rows(2).desired_width(460.0).hint_text("API_KEY=..."));
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let valid = !app.ui.new_mcp.0.trim().is_empty()
                && if app.ui.mcp_http_mode {
                    !app.ui.mcp_url.trim().is_empty()
                } else {
                    !app.ui.new_mcp.1.trim().is_empty()
                };
            let btn_lbl = if editing { l!("✓ Save server", "✓ Зберегти сервер") } else { l!("+ Add server", "+ Додати сервер") };
            if ui.add_enabled(valid, egui::Button::new(RichText::new(btn_lbl).size(12.5).color(TX)).fill(CARD2).stroke(Stroke::new(1.0, LINE)).rounding(8.0)).clicked() {
                let disabled_tools = app.ui.mcp_edit.and_then(|i| app.cfg.mcp_servers.get(i)).map(|s| s.disabled_tools.clone()).unwrap_or_default();
                let enabled = app.ui.mcp_edit.and_then(|i| app.cfg.mcp_servers.get(i)).map(|s| s.enabled).unwrap_or(true);
                let srv = if app.ui.mcp_http_mode {
                    McpServer {
                        name: app.ui.new_mcp.0.trim().into(),
                        url: app.ui.mcp_url.trim().into(),
                        headers: parse_kv_lines(&app.ui.mcp_headers, ':'),
                        enabled,
                        disabled_tools,
                        ..Default::default()
                    }
                } else {
                    McpServer {
                        name: app.ui.new_mcp.0.trim().into(),
                        command: app.ui.new_mcp.1.trim().into(),
                        args: crate::config::parse_cli_args(&app.ui.new_mcp.2),
                        cwd: Some(app.ui.mcp_cwd.trim().to_string()).filter(|c| !c.is_empty()),
                        env: parse_kv_lines(&app.ui.mcp_env, '='),
                        enabled,
                        disabled_tools,
                        ..Default::default()
                    }
                };
                if let Some(idx) = app.ui.mcp_edit {
                    if idx < app.cfg.mcp_servers.len() {
                        app.cfg.mcp_servers[idx] = srv;
                    }
                } else {
                    app.cfg.mcp_servers.push(srv);
                }
                clear_mcp_form(&mut app.ui);
                app.save_cfg();
                app.sync_mcp();
            }
            if editing && chip(ui, l!("Cancel", "Скасувати"), false).clicked() {
                clear_mcp_form(&mut app.ui);
            }
        });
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
    section_at(ui, l!("Local models", "Локальні моделі"), l!("Start, stop and status are in the “System” panel. Launch commands are here.", "Старт, стоп і статус — у панелі «Система». Тут — команди запуску."), true);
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
    section_at(ui, l!("Where data is stored", "Де зберігаються дані"), l!("Settings are in config.json, each session is a separate file in sessions/.", "Налаштування — config.json, кожна сесія — окремий файл у sessions/."), true);
    option_card(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(dir.display().to_string()).monospace().size(12.0).color(TX)).wrap());
        hairline(ui);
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
    });
    section(ui, l!("Current session", "Поточна сесія"), "");
    option_card(ui, |ui| {
        ui.horizontal(|ui| {
            if chip(ui, l!("⬇ Export to Markdown", "⬇ Експорт у Markdown"), false).clicked() {
                app.export();
            }
            if chip(ui, l!("⌫ Clear history", "⌫ Очистити історію"), false).clicked() {
                app.clear_session();
            }
        });
    });
    ui.add_space(10.0);
    ui.label(faint(l!("The MK_HARNESS_HOME variable overrides the data folder (handy for portable mode).", "Змінна MK_HARNESS_HOME перевизначає папку даних (зручно для портативного режиму).")));
}

/// Вікно «Підключення до ШІ»: активний статус, швидкий вибір моделей, хмарні API й локальні сервери.
fn connect(app: &mut DamaskApp, ctx: &egui::Context) {
    let mut close = false;
    let mut pick: Option<(usize, String)> = None;
    let frame = ctx.cumulative_pass_nr();
    let just_opened = ctx.data_mut(|d| {
        let k = egui::Id::new("connect_seen_frame");
        let prev: Option<u64> = d.get_temp(k);
        d.insert_temp(k, frame);
        prev.map_or(true, |p| p + 1 < frame)
    });
    if just_opened {
        app.discover(false);
        app.ui.connect_q.clear();
        app.ui.connect_show_key = false;
        sync_connect_draft_from_active(app);
    }

    close |= modal(ctx, "connect", l!("Connect to AI", "Підключення до ШІ"), 760.0, |ui| {
        // 1. Закріплений банер поточного активного підключення
        let prov_name = current_provider_display_name(app);
        let cur_model = app.active().model.clone();
        let is_local = crate::openai::is_local_url(&app.cfg.api.base_url);
        let has_key = !app.cfg.api.api_key.trim().is_empty();
        egui::Frame::none()
            .fill(CARD)
            .stroke(Stroke::new(1.0, LINE))
            .rounding(10.0)
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let led_col = match &app.conn {
                        Conn::Online => GREEN,
                        Conn::Checking => YELLOW,
                        Conn::Offline(_) => RED,
                    };
                    led_color(ui, led_col);
                    ui.label(bold(&prov_name, 13.0));
                    if !cur_model.is_empty() {
                        ui.label(faint("·"));
                        ui.label(RichText::new(short(&cur_model, 34)).monospace().size(12.0).color(TX));
                    }
                    status_pill(ui, &fmt_tokens(app.cfg.api.ctx_tokens), DIM);
                    if is_local {
                        status_pill(ui, l!("local", "локально"), BLUE);
                    } else if has_key {
                        status_pill(ui, l!("🔑 key set", "🔑 ключ є"), GREEN);
                    } else {
                        status_pill(ui, l!("⚠ no key", "⚠ без ключа"), YELLOW);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if chip(ui, l!("⚙ Providers", "⚙ Провайдери"), false).clicked() {
                            app.ui.connect = false;
                            app.ui.settings = true;
                            app.ui.settings_page = 1;
                        }
                        if app.scanning {
                            spinner(ui);
                        } else if icon(ui, "⟳", l!("Refresh servers & models", "Оновити сервери й моделі")).clicked() {
                            app.discover(false);
                            app.fetch_models();
                        }
                    });
                });
                if let Conn::Offline(err) = &app.conn {
                    ui.add_space(4.0);
                    ui.label(RichText::new(short(err, 95)).size(11.5).color(RED)).on_hover_text(err);
                }
            });

        ui.add_space(8.0);

        // 2. Сегментована панель вкладок
        egui::Frame::none()
            .fill(CARD)
            .stroke(Stroke::new(1.0, LINE_SOFT))
            .rounding(10.0)
            .inner_margin(Margin::same(3.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.columns(3, |cols| {
                    let tabs = [
                        (0u8, l!("⚡ Quick pick", "⚡ Швидкий вибір")),
                        (1u8, l!("☁ Cloud APIs", "☁ Хмарні API")),
                        (2u8, l!("🖥 Local & manual", "🖥 Локальні та вручну")),
                    ];
                    for (col, (idx, lbl)) in cols.iter_mut().zip(tabs) {
                        let on = app.ui.connect_tab == idx;
                        let r = col.add(
                            egui::Button::new(RichText::new(lbl).size(12.5).color(if on { TX } else { DIM }))
                                .fill(if on { ACC_SOFT } else { Color32::TRANSPARENT })
                                .stroke(if on { Stroke::new(1.0, ACC.linear_multiply(0.85)) } else { Stroke::NONE })
                                .rounding(7.0)
                                .min_size(Vec2::new(col.available_width(), 28.0)),
                        );
                        if r.hovered() {
                            col.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if r.clicked() {
                            app.ui.connect_tab = idx;
                        }
                    }
                });
            });

        ui.add_space(8.0);

        let cur_base = app.cfg.api.base_url.trim_end_matches('/').replace("://localhost", "://127.0.0.1");
        let cur_url = norm_url(&app.cfg.api.base_url);
        let h = (ctx.screen_rect().height() - 300.0).clamp(320.0, 460.0);

        egui::ScrollArea::vertical()
            .id_salt(("connect_scroll", app.ui.connect_tab))
            .min_scrolled_height(h)
            .max_height(h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                match app.ui.connect_tab {
                    // Вкладка 0: Швидкий вибір
                    0 => {
                        // Рядок пошуку
                        ui.horizontal(|ui| {
                            let has_q = !app.ui.connect_q.is_empty();
                            let w = (ui.available_width() - if has_q { 32.0 } else { 0.0 }).max(180.0);
                            styled_input(
                                ui,
                                &mut app.ui.connect_q,
                                l!("🔍 Filter models and providers…", "🔍 Фільтр моделей і провайдерів…"),
                                w,
                                false,
                            );
                            if has_q && icon(ui, "✕", l!("Clear filter", "Очистити фільтр")).clicked() {
                                app.ui.connect_q.clear();
                            }
                        });
                        ui.add_space(10.0);

                        // Моделі поточного підключення (live /models + curated)
                        let curated = curated_models_for_current(app);
                        let mut all_models = collect_connect_models(&app.models, &curated, &app.ui.connect_q);
                        if let Some(pos) = all_models.iter().position(|m| m == &cur_model) {
                            let active_m = all_models.remove(pos);
                            all_models.insert(0, active_m);
                        }
                        let show_all_id = egui::Id::new("connect_show_all_models");
                        let mut show_all = ui.ctx().data(|d| d.get_temp::<bool>(show_all_id)).unwrap_or(false);
                        let cap = 10usize;
                        let total_models = all_models.len();
                        let searching = !app.ui.connect_q.trim().is_empty();
                        ui.horizontal(|ui| {
                            ui.label(bold(l!("Models on current provider", "Моделі поточного підключення"), 12.5));
                            ui.label(faint(format!("· {prov_name} ({total_models})")));
                            if total_models > cap && !searching {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let lbl = if show_all {
                                        l!("▴ Collapse", "▴ Згорнути").to_string()
                                    } else {
                                        lf!("▾ Show all ({total_models})", "▾ Показати всі ({total_models})")
                                    };
                                    if chip(ui, lbl, show_all).clicked() {
                                        show_all = !show_all;
                                        ui.ctx().data_mut(|d| d.insert_temp(show_all_id, show_all));
                                    }
                                });
                            }
                        });
                        ui.add_space(4.0);
                        if !all_models.is_empty() {
                            let visible_models = if show_all || searching || total_models <= cap {
                                &all_models[..]
                            } else {
                                &all_models[..cap]
                            };
                            if let Some(m) = model_picker_grid(ui, visible_models, &cur_model) {
                                app.active_mut().model = m.clone();
                                app.save_cfg();
                                app.toast(lf!("Model: {m}", "Модель: {m}"));
                                close = true;
                            }
                        } else if searching {
                            ui.label(faint(lf!("No models match “{}”", "Немає моделей за запитом «{}»", app.ui.connect_q.trim())));
                        } else {
                            egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::symmetric(12.0, 9.0)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(faint(l!("Model list is empty — fetch from /models or configure a Cloud API.", "Список моделей порожній — завантаж з /models або налаштуй Хмарний API.")));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if chip(ui, l!("☁ Cloud APIs", "☁ Хмарні API"), false).clicked() {
                                            app.ui.connect_tab = 1;
                                        }
                                    });
                                });
                            });
                        }

                        ui.add_space(12.0);
                        // Збережені провайдери
                        let q_low = app.ui.connect_q.trim().to_lowercase();
                        ui.horizontal(|ui| {
                            ui.label(bold(l!("Saved providers", "Збережені провайдери"), 12.5));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if chip(ui, l!("+ Add…", "+ Додати…"), false).clicked() {
                                    app.ui.connect_tab = 1;
                                }
                                if chip(ui, l!("+ Save current", "+ Зберегти поточний"), false).clicked() {
                                    let name = current_provider_display_name(app);
                                    let prof = ProviderProfile {
                                        name: name.clone(),
                                        base_url: app.cfg.api.base_url.clone(),
                                        api_key: app.cfg.api.api_key.clone(),
                                        model: app.active().model.clone(),
                                        ctx_tokens: app.cfg.api.ctx_tokens,
                                        curated_models: curated_models_for_current(app),
                                    };
                                    if let Some(existing) = app.cfg.providers.iter_mut().find(|x| x.name == name) {
                                        *existing = prof;
                                    } else {
                                        app.cfg.providers.push(prof);
                                    }
                                    app.save_cfg();
                                    app.toast(lf!("Provider saved: {name}", "Провайдер збережено: {name}"));
                                }
                            });
                        });
                        ui.add_space(4.0);
                        let visible_provs: Vec<(usize, ProviderProfile)> = app
                            .cfg
                            .providers
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| {
                                q_low.is_empty()
                                    || p.name.to_lowercase().contains(&q_low)
                                    || p.model.to_lowercase().contains(&q_low)
                                    || p.base_url.to_lowercase().contains(&q_low)
                            })
                            .map(|(i, p)| (i, p.clone()))
                            .collect();
                        if visible_provs.is_empty() {
                            if app.cfg.providers.is_empty() {
                                egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::symmetric(12.0, 9.0)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(faint(l!(
                                        "No saved providers yet — save the current connection or add cloud providers for 1-click switching.",
                                        "Поки немає збережених провайдерів — збережи поточне підключення або додай хмарних провайдерів для перемикання в 1 клік."
                                    )));
                                });
                            }
                        } else {
                            let mut use_idx: Option<usize> = None;
                            let mut del_idx: Option<usize> = None;
                            for (i, p) in &visible_provs {
                                let active = norm_url(&p.base_url) == cur_url && (p.model.is_empty() || p.model == cur_model);
                                egui::Frame::none()
                                    .fill(CARD)
                                    .stroke(Stroke::new(1.0, if active { ACC } else { LINE_SOFT }))
                                    .rounding(10.0)
                                    .inner_margin(Margin::symmetric(12.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(bold(&p.name, 12.5));
                                            if !p.model.is_empty() {
                                                ui.label(RichText::new(short(&p.model, 30)).monospace().size(11.5).color(DIM));
                                            }
                                            ui.label(faint(short(&p.base_url, 30)));
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if icon(ui, "✕", l!("Delete provider", "Видалити провайдер")).clicked() {
                                                    del_idx = Some(*i);
                                                }
                                                if chip(ui, if active { l!("✓ Active", "✓ Активний") } else { l!("Use", "Обрати") }, active).clicked() {
                                                    use_idx = Some(*i);
                                                }
                                            });
                                        });
                                    });
                                ui.add_space(4.0);
                            }
                            if let Some(i) = use_idx {
                                let prof = app.cfg.providers[i].clone();
                                apply_provider_profile(app, &prof, true);
                                close = true;
                            }
                            if let Some(i) = del_idx {
                                app.cfg.providers.remove(i);
                                app.save_cfg();
                            }
                        }

                        ui.add_space(12.0);
                        // Локальні сервери на ПК
                        ui.horizontal(|ui| {
                            ui.label(bold(l!("Local servers on this PC", "Локальні сервери на ПК"), 12.5));
                            if app.scanning {
                                spinner(ui);
                            }
                        });
                        ui.add_space(4.0);
                        let mut shown_local = 0usize;
                        for (fi, f) in app.found.iter().enumerate() {
                            let matched_models: Vec<&String> = f
                                .models
                                .iter()
                                .filter(|m| q_low.is_empty() || m.to_lowercase().contains(&q_low) || f.name.to_lowercase().contains(&q_low))
                                .take(if q_low.is_empty() { 10 } else { 24 })
                                .collect();
                            if !q_low.is_empty() && matched_models.is_empty() && !f.name.to_lowercase().contains(&q_low) {
                                continue;
                            }
                            shown_local += 1;
                            let here = f.base == cur_base;
                            egui::Frame::none()
                                .fill(CARD)
                                .stroke(Stroke::new(1.0, if here { GREEN.linear_multiply(0.6) } else { LINE_SOFT }))
                                .rounding(10.0)
                                .inner_margin(Margin::symmetric(12.0, 8.0))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        led(ui, true);
                                        ui.label(bold(&f.name, 12.5));
                                        ui.label(faint(f.base.trim_start_matches("http://127.0.0.1")));
                                        if f.models.is_empty() {
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if chip(ui, l!("Connect", "Підключити"), false).clicked() {
                                                    pick = Some((fi, String::new()));
                                                }
                                            });
                                        }
                                    });
                                    for m in matched_models {
                                        let on = here && *m == cur_model;
                                        let r = ui.add(
                                            egui::Button::new(RichText::new(format!("{}  {}", if on { "✓" } else { " " }, m)).size(12.0).color(if on { GREEN } else { TX }))
                                                .fill(Color32::TRANSPARENT)
                                                .stroke(Stroke::NONE)
                                                .rounding(7.0)
                                                .min_size(Vec2::new(ui.available_width(), 24.0)),
                                        );
                                        if r.clicked() {
                                            pick = Some((fi, (*m).clone()));
                                        }
                                    }
                                });
                            ui.add_space(5.0);
                        }
                        if shown_local == 0 && !app.scanning {
                            if matches!(app.conn, Conn::Online) {
                                ui.horizontal(|ui| {
                                    ui.label(faint(l!("No local servers running on this PC", "Локальні сервери на ПК зараз не запущені")));
                                    if chip(ui, l!("▶ Start local model", "▶ Запустити локальну модель"), false).clicked() {
                                        app.cfg.show_right = true;
                                        app.ui.tab = Tab::System;
                                        app.ui.connect = false;
                                    }
                                });
                            } else {
                                egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::same(14.0)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(bold(l!("No local server found", "Локальний сервер не знайдено"), 13.0));
                                    ui.add_space(3.0);
                                    ui.label(faint(l!(
                                        "Start a local engine in the System panel or configure a Cloud API provider.",
                                        "Запусти локальний двигун у панелі «Система» або підключи хмарний API."
                                    )));
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        if primary(ui, l!("▶ Start local model", "▶ Запустити локальну модель")).clicked() {
                                            app.cfg.show_right = true;
                                            app.ui.tab = Tab::System;
                                            app.ui.connect = false;
                                        }
                                        if chip(ui, l!("☁ Configure Cloud API", "☁ Налаштувати хмарний API"), false).clicked() {
                                            app.ui.connect_tab = 1;
                                        }
                                    });
                                });
                            }
                        }
                    }

                    // Вкладка 1: Хмарні API (2-кроковий потік: пресет -> чернетка з ключем/моделлю -> Підключити)
                    1 => {
                        ui.label(bold(l!("1. Choose a provider template", "1. Вибери шаблон провайдера"), 12.5));
                        ui.add_space(4.0);
                        let draft_url = norm_url(&app.ui.connect_draft.base_url);
                        let mut picked_preset: Option<ProviderProfile> = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for p in crate::config::default_provider_presets()
                                .into_iter()
                                .filter(|p| !crate::openai::is_local_url(&p.base_url))
                            {
                                let on = !draft_url.is_empty() && norm_url(&p.base_url) == draft_url;
                                if chip(ui, &p.name, on)
                                    .on_hover_text(format!("{}\nctx: {}", p.base_url, fmt_tokens(p.ctx_tokens)))
                                    .clicked()
                                {
                                    picked_preset = Some(p);
                                }
                            }
                        });
                        if let Some(p) = picked_preset {
                            load_preset_into_connect_draft(app, &p);
                        }

                        ui.add_space(10.0);
                        ui.label(bold(l!("2. Connection details", "2. Налаштування підключення"), 12.5));
                        ui.add_space(4.0);
                        if connect_draft_form(app, ui, true, "connect_cloud_grid") {
                            close = true;
                        }
                    }

                    // Вкладка 2: Локальні та вручну
                    _ => {
                        ui.horizontal(|ui| {
                            ui.label(bold(l!("Local servers on this PC", "Знайдено на цьому ПК"), 12.5));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if chip(ui, l!("⬇ Download models", "⬇ Завантажити моделі"), false).clicked() {
                                    app.ui.connect = false;
                                    super::model_manager::open(app);
                                }
                                if chip(ui, l!("▶ System panel", "▶ Панель «Система»"), false).clicked() {
                                    app.cfg.show_right = true;
                                    app.ui.tab = Tab::System;
                                    app.ui.connect = false;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        if app.found.is_empty() && !app.scanning {
                            ui.label(faint(l!("No running local servers detected.", "Запущених локальних серверів не виявлено.")));
                        } else {
                            for (fi, f) in app.found.iter().enumerate() {
                                let here = f.base == cur_base;
                                egui::Frame::none()
                                    .fill(CARD)
                                    .stroke(Stroke::new(1.0, if here { GREEN.linear_multiply(0.6) } else { LINE_SOFT }))
                                    .rounding(10.0)
                                    .inner_margin(Margin::symmetric(12.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            led(ui, true);
                                            ui.label(bold(&f.name, 12.5));
                                            ui.label(faint(f.base.trim_start_matches("http://127.0.0.1")));
                                            if f.models.is_empty() {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if chip(ui, l!("Connect", "Підключити"), false).clicked() {
                                                        pick = Some((fi, String::new()));
                                                    }
                                                });
                                            }
                                        });
                                        for m in f.models.iter().take(12) {
                                            let on = here && *m == cur_model;
                                            let r = ui.add(
                                                egui::Button::new(RichText::new(format!("{}  {}", if on { "✓" } else { " " }, m)).size(12.0).color(if on { GREEN } else { TX }))
                                                    .fill(Color32::TRANSPARENT)
                                                    .stroke(Stroke::NONE)
                                                    .rounding(7.0)
                                                    .min_size(Vec2::new(ui.available_width(), 24.0)),
                                            );
                                            if r.clicked() {
                                                pick = Some((fi, m.clone()));
                                            }
                                        }
                                    });
                                ui.add_space(4.0);
                            }
                        }

                        ui.add_space(10.0);
                        ui.label(bold(l!("Quick local presets", "Швидкі локальні пресети"), 12.5));
                        ui.add_space(4.0);
                        let draft_url = norm_url(&app.ui.connect_draft.base_url);
                        let mut picked_local: Option<ProviderProfile> = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for p in crate::config::default_provider_presets()
                                .into_iter()
                                .filter(|p| crate::openai::is_local_url(&p.base_url))
                            {
                                let on = !draft_url.is_empty() && norm_url(&p.base_url) == draft_url;
                                if chip(ui, &p.name, on).clicked() {
                                    picked_local = Some(p);
                                }
                            }
                        });
                        if let Some(p) = picked_local {
                            load_preset_into_connect_draft(app, &p);
                        }

                        ui.add_space(10.0);
                        ui.label(bold(l!("Custom endpoint (manual)", "Власний сервер (вручну)"), 12.5));
                        ui.add_space(4.0);
                        if connect_draft_form(app, ui, false, "connect_manual_grid") {
                            close = true;
                        }
                    }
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
    let close = modal(ctx, "complex", l!("Autonomous work", "Автономна робота"), 680.0, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add(egui::Label::new(dim(l!("Turn on “⟳ Autonomous” in the input box and describe the task — the agent will go through the stages below on its own.", "Увімкни «⟳ Автономно» в полі вводу і опиши задачу — агент пройде етапи нижче сам."))).wrap());
        ui.add_space(6.0);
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
    let closed = modal(ctx, "ask", l!("🔒 The agent asks for permission", "🔒 Агент просить дозволу"), 640.0, |ui| {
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
    Fork,
    Diff,
    Complex,
    Settings,
    Folder,
    Compact,
    Context,
    Orchestra,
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
        (l!("⑂ Fork session", "⑂ Розгалужити сесію").into(), "/fork".into(), PalItem::Fork),
        (l!("👁 Git Diff Inspector", "👁 Інспектор Git Diff").into(), "/diff".into(), PalItem::Diff),
        (l!("⟳ Autonomous mode: on/off", "⟳ Автономний режим: увімк./вимк.").into(), "Ctrl+Enter".into(), PalItem::Complex),
        (l!("⬇ Models: Damask Engine and Qwen4", "⬇ Моделі: Damask Engine і Qwen4").into(), l!("download", "завантажити").into(), PalItem::Models),
        (l!("🖥 System: monitoring and models", "🖥 Система: моніторинг і моделі").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::System)),
        (l!("📋 Plan", "📋 План").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::Plan)),
        (l!("📡 Events", "📡 Події").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::Events)),
        (l!("📁 Project: AGENTS.md and skills", "📁 Проєкт: AGENTS.md і скіли").into(), l!("panel", "панель").into(), PalItem::Tab(Tab::Project)),
        (l!("📂 Choose project folder", "📂 Вибрати папку проєкту").into(), "/cwd".into(), PalItem::Folder),
        (l!("🗜 Compact context", "🗜 Стиснути контекст").into(), "/compact".into(), PalItem::Compact),
        (l!("📊 Context Window Inspector", "📊 Інспектор вікна контексту").into(), "/context".into(), PalItem::Context),
        (l!("🎼 Multi-agent Orchestra", "🎼 Мультиагентний Оркестратор").into(), "/orchestra".into(), PalItem::Orchestra),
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
    let sh = (ctx.screen_rect().height() * 0.54).clamp(300.0, 460.0);
    let close = modal(ctx, "palette", l!("Command palette", "Командна палітра"), 640.0, |ui| {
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
        egui::ScrollArea::vertical()
            .min_scrolled_height(sh.min(340.0))
            .max_height(sh)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (k, &idx) in filtered.iter().enumerate() {
                    let (t, h, _) = &items[idx];
                    let on = k == app.ui.palette_sel;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
                    if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                        app.ui.palette_sel = k;
                    }
                    let p = ui.painter();
                    if on {
                        p.rect_filled(rect, 8.0, CARD2);
                    }
                    let tg = p.layout_no_wrap(short(t, 64), egui::FontId::proportional(13.5), if on { TX } else { DIM });
                    p.galley(egui::pos2(rect.left() + 12.0, rect.center().y - tg.size().y / 2.0), tg, TX);
                    if !h.is_empty() {
                        let hg = p.layout_no_wrap(h.clone(), egui::FontId::proportional(11.0), DIM);
                        let pad = Vec2::new(8.0, 3.0);
                        let badge_size = hg.size() + pad * 2.0;
                        let badge_rect = egui::Rect::from_min_size(
                            egui::pos2(rect.right() - 10.0 - badge_size.x, rect.center().y - badge_size.y / 2.0),
                            badge_size,
                        );
                        p.rect(badge_rect, 5.0, CODE_BG, Stroke::new(1.0, LINE_SOFT));
                        p.galley(badge_rect.min + pad, hg, DIM);
                    }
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
            PalItem::Fork => app.fork_session(),
            PalItem::Diff => app.open_diff(None),
            PalItem::Complex => app.ui.autonomous = !app.ui.autonomous,
            PalItem::Settings => app.ui.settings = true,
            PalItem::Models => super::model_manager::open(app),
            PalItem::Folder => app.pick_folder(),
            PalItem::Compact => app.start(Job::Compact, ctx),
            PalItem::Context => app.ui.context_modal = true,
            PalItem::Orchestra => app.ui.orchestra = true,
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

fn context_inspector(app: &mut DamaskApp, ctx: &egui::Context) {
    let mcp_tools = app.mcp.try_lock().map(|p| p.defs()).unwrap_or_default();
    let builtin_tools = crate::tools::defs(app.cfg.web_tool);
    let bd = crate::agent::context_breakdown(&app.active().history, app.cfg.api.ctx_tokens, &builtin_tools, &mcp_tools, &app.project);
    let limit = bd.ctx_limit.max(1) as f32;
    let pct = (bd.total_used as f32 / limit) * 100.0;

    let col_sys = Color32::from_rgb(0x9b, 0x87, 0xf5);
    let col_agents = Color32::from_rgb(0xc0, 0x84, 0xfc);
    let col_tools = BLUE;
    let col_mcp = Color32::from_rgb(0x38, 0xbd, 0xf8);
    let col_user = GREEN;
    let col_asst = ACC;
    let col_tout = YELLOW;
    let col_img = RED;
    let col_free = Color32::from_rgb(0x28, 0x2f, 0x3d);

    let segments: [(&str, u32, Color32); 8] = [
        (l!("System Prompt", "Системний промпт"), bd.system_prompt, col_sys),
        (l!("AGENTS.md & Skills", "AGENTS.md і Скіли"), bd.agents_and_skills, col_agents),
        (l!("Built-in Tools", "Вбудовані тули"), bd.builtin_tools, col_tools),
        (l!("MCP Tools", "MCP-тули"), bd.mcp_tools, col_mcp),
        (l!("User Messages", "Повідомлення користувача"), bd.user_messages, col_user),
        (l!("Assistant Messages", "Відповіді асистента"), bd.assistant_messages, col_asst),
        (l!("Tool Outputs", "Виводи тулів"), bd.tool_outputs, col_tout),
        (l!("Images", "Зображення"), bd.images, col_img),
    ];

    let mut do_compact = false;
    let mut do_mask = false;
    let busy = app.is_running();

    let ctx_h = (ctx.screen_rect().height() - 190.0).clamp(380.0, 560.0);
    let close = modal(ctx, "context_inspector", l!("Context Window Inspector", "Інспектор вікна контексту"), 700.0, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("ctx_insp_scroll")
            .min_scrolled_height(ctx_h)
            .max_height(ctx_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                ui.horizontal(|ui| {
                    ui.label(bold(
                        format!("{} / {} ({:.1}%)", fmt_tokens(bd.total_used), fmt_tokens(bd.ctx_limit), pct),
                        14.0,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(faint(lf!("free: {}", "вільно: {}", fmt_tokens(bd.free))));
                    });
                });
                ui.add_space(6.0);

                // Сегментований горизонтальний бар + вертикальна лінія порогу 75%
                let bar_w = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 22.0), Sense::hover());
                let bar_rect = egui::Rect::from_min_size(rect.min, Vec2::new(bar_w, 14.0));
                let p = ui.painter();
                p.rect_filled(bar_rect, 5.0, col_free);
                let mut cursor_x = bar_rect.left();
                for (_, tok, col) in &segments {
                    if *tok == 0 {
                        continue;
                    }
                    let w = (bar_rect.width() * (*tok as f32 / limit)).min(bar_rect.right() - cursor_x);
                    if w > 0.5 {
                        let seg = egui::Rect::from_min_size(egui::pos2(cursor_x, bar_rect.top()), Vec2::new(w, bar_rect.height()));
                        p.rect_filled(seg, 2.0, *col);
                        cursor_x += w;
                    }
                }
                // 75% auto-compact threshold line
                let thresh_x = bar_rect.left() + bar_rect.width() * 0.75;
                p.line_segment(
                    [egui::pos2(thresh_x, bar_rect.top() - 2.0), egui::pos2(thresh_x, bar_rect.bottom() + 2.0)],
                    Stroke::new(1.5, YELLOW),
                );
                p.text(
                    egui::pos2(thresh_x, bar_rect.bottom() + 3.0),
                    Align2::CENTER_TOP,
                    "75%",
                    egui::FontId::proportional(10.0),
                    YELLOW,
                );

                ui.add_space(10.0);
                // Таблиця категорій
                egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (label, tok, col) in &segments {
                        let p_cat = (*tok as f32 / limit) * 100.0;
                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                            ui.painter().circle_filled(dr.center(), 4.0, *col);
                            ui.label(RichText::new(*label).size(12.5).color(if *tok > 0 { TX } else { FAINT }));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(faint(format!("{p_cat:4.1}%")));
                                ui.label(RichText::new(fmt_tokens(*tok)).monospace().size(12.0).color(if *tok > 0 { DIM } else { FAINT }));
                            });
                        });
                    }
                    ui.separator();
                    let p_free = (bd.free as f32 / limit) * 100.0;
                    ui.horizontal(|ui| {
                        let (dr, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(dr.center(), 4.0, col_free);
                        ui.label(RichText::new(l!("Free", "Вільно")).size(12.5).color(DIM));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(faint(format!("{p_free:4.1}%")));
                            ui.label(RichText::new(fmt_tokens(bd.free)).monospace().size(12.0).color(GREEN));
                        });
                    });
                });

                // Топ-5 найважчих елементів
                if !bd.top_items.is_empty() {
                    ui.add_space(8.0);
                    ui.label(bold(l!("Top-5 heaviest items", "Топ-5 найважчих елементів"), 12.5));
                    ui.add_space(3.0);
                    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for item in &bd.top_items {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(item.category).monospace().size(10.5).color(BLUE));
                                ui.label(RichText::new(short(&item.label, 52)).size(12.0).color(TX));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(fmt_tokens(item.tokens)).monospace().size(11.5).color(DIM));
                                });
                            });
                        }
                    });
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if primary(ui, l!("⚡ Compact (/compact)", "⚡ Стиснути (/compact)")).clicked() {
                            do_compact = true;
                        }
                        if chip(ui, l!("🧹 Mask old tool outputs", "🧹 Замаскувати старі виводи тулів"), false).clicked() {
                            do_mask = true;
                        }
                    });
                });
            });
    });

    if do_mask {
        let n = crate::agent::mask_tool_outputs_now(&mut app.active_mut().history, 6);
        app.save_active();
        app.toast(lf!("Masked {n} old tool outputs", "Замасковано {n} старих виводів тулів"));
    }
    if do_compact {
        app.ui.context_modal = false;
        app.start(Job::Compact, ctx);
    } else if close {
        app.ui.context_modal = false;
    }
}

fn diff_inspector(app: &mut DamaskApp, ctx: &egui::Context) {
    let Some((title, diff)) = app.ui.diff_modal.clone() else { return };
    let width = (ctx.screen_rect().width() - 48.0).clamp(480.0, 1040.0);
    let max_h = (ctx.screen_rect().height() - 170.0).clamp(420.0, 740.0);
    let mut copied = false;
    let close = modal(ctx, "diff_inspector", &title, width, |ui| {
        if diff.trim().is_empty() {
            ui.add_space(6.0);
            ui.label(dim(l!(
                "No diff to display (working tree clean or file unchanged).",
                "Немає змін для показу (робоче дерево чисте або файл не змінено)."
            )));
            ui.add_space(8.0);
        } else {
            egui::ScrollArea::vertical()
                .id_salt("diff_inspector_scroll")
                .min_scrolled_height(max_h)
                .max_height(max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.0);
                    super::markdown::render(ui, &format!("```diff\n{diff}\n```"), 9_887_123);
                });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if !diff.trim().is_empty() && chip(ui, l!("⧉ Copy diff", "⧉ Копіювати diff"), false).clicked() {
                copied = true;
            }
        });
    });
    if copied {
        ctx.copy_text(diff);
        app.toast(l!("Copied", "Скопійовано"));
    }
    if close {
        app.ui.diff_modal = None;
    }
}

fn toast(app: &mut DamaskApp, ctx: &egui::Context) {
    let Some((msg, t)) = &app.toast else { return };
    let alpha = (1.0 - (t.elapsed().as_secs_f32() - 3.4).max(0.0) / 0.6).clamp(0.0, 1.0);
    egui::Area::new(Id::new("toast")).order(Order::Tooltip).anchor(Align2::RIGHT_TOP, [-16.0, 60.0]).interactable(false).show(ctx, |ui| {
        egui::Frame::none()
            .fill(CARD2.linear_multiply(alpha))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0x2c, 0x44, 0x32).linear_multiply(alpha)))
            .rounding(10.0)
            .inner_margin(Margin::symmetric(16.0, 10.0))
            .shadow(ctx.style().visuals.popup_shadow)
            .show(ui, |ui| {
                ui.set_max_width(380.0);
                ui.add(egui::Label::new(RichText::new(msg).size(12.5).color(TX.linear_multiply(alpha))).wrap());
            });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn collect_connect_models_dedups_and_filters() {
        let live = vec!["gpt-4.1".into(), "deepseek-v4".into(), "  ".into()];
        let curated = vec!["deepseek-v4".into(), "claude-sonnet".into()];
        assert_eq!(
            super::collect_connect_models(&live, &curated, ""),
            vec!["gpt-4.1", "deepseek-v4", "claude-sonnet"]
        );
        assert_eq!(
            super::collect_connect_models(&live, &curated, "DEEP"),
            vec!["deepseek-v4"]
        );
    }
}
