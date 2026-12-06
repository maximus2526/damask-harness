//! Панелі: сайдбар, топбар, рядок стану, композер, права панель.
//! Принцип: на екрані лише головне, деталі — за наведенням або кліком.
use super::theme::*;
use super::{Action, Conn, EvKind, MkApp, Tab};
use crate::agent::{todos_done, TodoStatus};
use crate::config::{Permission, ThinkingLevel};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Rounding, Sense, Stroke, Vec2};

const SLASH: [(&str, &str); 8] = [
    ("/compact", "стиснути контекст зараз"),
    ("/clear", "очистити історію сесії"),
    ("/retry", "повторити останній запит"),
    ("/model ", "змінити модель сесії"),
    ("/think ", "мислення: none · low · medium · high"),
    ("/cwd", "вибрати папку проєкту"),
    ("/export", "експорт сесії в Markdown"),
    ("/complex ", "комплексна робота з цією задачею"),
];

fn think_short(l: ThinkingLevel) -> &'static str {
    match l {
        ThinkingLevel::None => "без мислення",
        ThinkingLevel::Low => "мислення: низьке",
        ThinkingLevel::Medium => "мислення: середнє",
        ThinkingLevel::High => "мислення: високе",
    }
}

/// Кнопка стану підключення: ● Damask · qwen3 — клік відкриває «Підключення до ШІ».
pub fn conn_button(app: &mut MkApp, ui: &mut egui::Ui) {
    let (col, text) = match &app.conn {
        Conn::Online => (GREEN, format!("{} · {}", app.server_name(), short(&app.active().model, 26))),
        Conn::Checking => (YELLOW, "перевіряю з'єднання…".to_string()),
        Conn::Offline(_) if app.scanning => (YELLOW, "шукаю локальний ШІ…".to_string()),
        Conn::Offline(_) => (RED, "ШІ не підключено — підключити".to_string()),
    };
    let tip = match &app.conn {
        Conn::Online => format!("{}\nмоделей на сервері: {}\nклік — змінити сервер або модель", app.cfg.api.base_url, app.models.len()),
        Conn::Offline(e) => format!("{}\n{}\nклік — знайти й підключити", app.cfg.api.base_url, short(e, 120)),
        Conn::Checking => app.cfg.api.base_url.clone(),
    };
    let r = egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(9.0).inner_margin(Margin::symmetric(10.0, 4.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            if matches!(app.conn, Conn::Checking) || app.scanning {
                spinner(ui);
            } else {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.5, col);
            }
            ui.label(RichText::new(text).size(12.5).color(if col == GREEN { TX } else { col }));
            ui.label(RichText::new("⌄").size(11.0).color(FAINT));
        });
    });
    let resp = r.response.interact(Sense::click()).on_hover_text(tip);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        app.ui.connect = true;
        if app.found.is_empty() && !app.scanning {
            app.discover(false);
        }
    }
}

pub fn top_bar(app: &mut MkApp, ctx: &egui::Context) {
    egui::TopBottomPanel::top("top")
        .exact_height(46.0)
        .frame(egui::Frame::none().fill(BG).inner_margin(Margin::symmetric(16.0, 0.0)))
        .show(ctx, |ui| {
            // прогрес плану — тонка смуга вгорі
            let todos = &app.active().todos;
            if !todos.is_empty() {
                let r = ui.max_rect();
                let frac = todos_done(todos) as f32 / todos.len() as f32;
                let bar = egui::Rect::from_min_size(egui::pos2(r.left() - 16.0, r.top()), Vec2::new((r.width() + 32.0) * frac, 2.0));
                ui.painter().rect_filled(bar, Rounding::ZERO, if frac >= 1.0 { GREEN } else { ACC });
            }
            ui.horizontal_centered(|ui| {
                let name = app.active().name.clone();
                let r = ui.add(egui::Label::new(bold(short(&name, 40), 14.0)).sense(Sense::click())).on_hover_text("Подвійний клік — перейменувати");
                if r.double_clicked() {
                    app.ui.rename = Some((app.cfg.active, name));
                }
                ui.add_space(8.0);
                conn_button(app, ui);
                // мислення — компактне меню
                let th = app.active().thinking;
                let col = if th == ThinkingLevel::None { FAINT } else { DIM };
                dropdown(ui, "think_menu", RichText::new(format!("✦ {}  ⌄", think_short(th))).size(12.0).color(col), "Глибина міркувань моделі для цієї сесії", |ui| {
                    for l in ThinkingLevel::all() {
                        if ui.selectable_label(l == th, l.label()).clicked() {
                            app.active_mut().thinking = l;
                            app.save_cfg();
                        }
                    }
                    ui.separator();
                    ui.label(faint("Більше мислення — точніше, але повільніше."));
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let panel_tip = if app.cfg.show_right { "Сховати панель (план, події, система)" } else { "Показати панель: план, події, система, проєкт" };
                    if icon(ui, "◧", panel_tip).clicked() {
                        app.cfg.show_right = !app.cfg.show_right;
                        app.save_cfg();
                    }
                    if let Some(r) = &app.run {
                        if r.session_id == app.active().id {
                            ui.label(RichText::new(fmt_dur(r.started.elapsed().as_secs())).color(GREEN).size(12.0));
                        }
                    }
                    // контекст: лише тонка смужка, цифри — за наведенням
                    let id = app.active().id;
                    let (used, tps) = app.usage.get(&id).copied().unwrap_or((app.active().approx_tokens(), 0.0));
                    if used > 0 {
                        let ctxw = app.cfg.api.ctx_tokens.max(1);
                        let frac = used as f32 / ctxw as f32;
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, 14.0), Sense::hover());
                        let bar_r = egui::Rect::from_center_size(rect.center(), Vec2::new(46.0, 4.0));
                        ui.painter().rect_filled(bar_r, 2.0, LINE);
                        let mut f = bar_r;
                        f.set_width(bar_r.width() * frac.clamp(0.0, 1.0));
                        ui.painter().rect_filled(f, 2.0, load_color(frac * 100.0));
                        let speed = if tps > 0.0 { format!("\nшвидкість: {tps:.0} ток/с") } else { String::new() };
                        resp.on_hover_text(format!("Контекст: {} / {} токенів ({:.0}%){speed}\nНа 75% старі виводи тулів стискаються автоматично.", fmt_tokens(used), fmt_tokens(ctxw), frac * 100.0));
                    }
                });
            });
        });
}

pub fn status_bar(app: &mut MkApp, ctx: &egui::Context) {
    egui::TopBottomPanel::bottom("status")
        .exact_height(24.0)
        .frame(egui::Frame::none().fill(SIDE).inner_margin(Margin::symmetric(14.0, 0.0)).stroke(Stroke::new(1.0, LINE_SOFT)))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if let Some(r) = &app.run {
                    spinner(ui);
                    ui.label(RichText::new(short(&r.status, 70)).size(11.5).color(DIM));
                }
                if !app.queue.is_empty() {
                    ui.label(RichText::new(format!("черга: {}", app.queue.len())).color(YELLOW).size(11.5));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if app.cfg.ui.status_monitor {
                        let snap = app.monitor.snap.lock().map(|s| s.clone()).unwrap_or_default();
                        let gib = crate::sysmon::gib;
                        let (text, col) = match &snap.gpu {
                            Some(g) => (format!("VRAM {:.1}/{:.0} GB", gib(g.vram_used), gib(g.vram_total)), load_color(g.vram_pct())),
                            None => (format!("RAM {:.0}%", snap.ram_pct()), FAINT),
                        };
                        let mut tip = format!("CPU {:.0}% · RAM {:.1}/{:.0} GB", snap.cpu, gib(snap.ram_used), gib(snap.ram_total));
                        if let Some(g) = &snap.gpu {
                            tip.push_str(&format!("\n{} · {}% · {}°C · {:.0} Вт", g.name, g.util, g.temp, g.power_w));
                        }
                        tip.push_str("\nклік — моніторинг і локальні моделі");
                        let r = ui.add(egui::Label::new(RichText::new(text).size(11.5).color(col)).sense(Sense::click())).on_hover_text(tip);
                        if r.clicked() {
                            app.cfg.show_right = true;
                            app.ui.tab = Tab::System;
                        }
                    }
                    if !app.cfg.mcp_servers.is_empty() {
                        let ok = app.mcp_status.iter().filter(|m| m.tools > 0).count();
                        let tip: Vec<String> = app.mcp_status.iter().map(|m| format!("{}: {}", m.name, if m.tools > 0 { format!("{} тулів", m.tools) } else if let Some(e) = &m.error { short(e, 60) } else { "очікує".into() })).collect();
                        ui.label(faint(format!("MCP {ok}/{}", app.cfg.mcp_servers.len()))).on_hover_text(tip.join("\n"));
                    }
                });
            });
        });
}

/// Межі днів (локальний час) для груп сесій.
fn day_group(updated: u64) -> usize {
    if updated == 0 {
        return 4;
    }
    let off = super::tz_offset_secs();
    let now = crate::config::unix_now() as i64 + off;
    let today = now - now.rem_euclid(86_400);
    let t = updated as i64 + off;
    if t >= today {
        0
    } else if t >= today - 86_400 {
        1
    } else if t >= today - 7 * 86_400 {
        2
    } else if t >= today - 30 * 86_400 {
        3
    } else {
        4
    }
}
const GROUPS: [&str; 5] = ["Сьогодні", "Вчора", "Останні 7 днів", "Останні 30 днів", "Раніше"];

pub fn sidebar(app: &mut MkApp, ctx: &egui::Context) {
    egui::SidePanel::left("side")
        .resizable(false)
        .exact_width(252.0)
        .frame(egui::Frame::none().fill(SIDE).stroke(Stroke::new(1.0, LINE_SOFT)))
        .show(ctx, |ui| {
            egui::Frame::none().inner_margin(Margin { left: 14.0, right: 14.0, top: 12.0, bottom: 6.0 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    ui.painter().rect_filled(r, Rounding::same(7.0), ACC);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "MK", egui::FontId::new(10.5, bold_family()), Color32::from_rgb(0x14, 0x14, 0x14));
                    ui.label(bold("MK-Harness", 14.0)).on_hover_text(format!("локальний агент · v{}", env!("CARGO_PKG_VERSION")));
                });
                ui.add_space(10.0);
                let r = ui.add(
                    egui::Button::new(RichText::new("✎  Нова сесія").size(13.0).color(TX))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .rounding(10.0)
                        .min_size(Vec2::new(ui.available_width(), 34.0)),
                );
                if r.on_hover_text("Ctrl+T").clicked() {
                    app.new_session();
                }
                if app.cfg.sessions.len() > 6 {
                    ui.add_space(6.0);
                    ui.add(egui::TextEdit::singleline(&mut app.ui.session_q).hint_text("⌕  Пошук сесій").desired_width(f32::INFINITY));
                }
            });
            egui::TopBottomPanel::bottom("side_foot").frame(egui::Frame::none().inner_margin(Margin::symmetric(10.0, 8.0))).show_separator_line(false).show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    if side_link(ui, "⚙  Налаштування").clicked() {
                        app.ui.settings = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon(ui, "🖥", "Система: моніторинг ПК і локальні моделі").clicked() {
                            app.cfg.show_right = true;
                            app.ui.tab = Tab::System;
                        }
                    });
                });
            });
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                egui::Frame::none().inner_margin(Margin::symmetric(8.0, 4.0)).show(ui, |ui| {
                    session_list(app, ui);
                });
            });
        });
}

fn side_link(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ghost(ui, RichText::new(text).size(12.5).color(DIM), "")
}

fn session_list(app: &mut MkApp, ui: &mut egui::Ui) {
    let q = app.ui.session_q.trim().to_lowercase();
    let mut order: Vec<usize> = (0..app.cfg.sessions.len()).filter(|&i| q.is_empty() || app.cfg.sessions[i].name.to_lowercase().contains(&q)).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(app.cfg.sessions[i].updated));
    let running_id = app.run.as_ref().map(|r| r.session_id);
    let mut switch = None;
    let mut last_group = usize::MAX;
    let w = ui.available_width();
    for i in order {
        let g = day_group(app.cfg.sessions[i].updated);
        if g != last_group {
            last_group = g;
            ui.add_space(if g == 0 { 2.0 } else { 10.0 });
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new(GROUPS[g]).size(11.0).color(FAINT));
            });
            ui.add_space(2.0);
        }
        // перейменування на місці
        if let Some((ri, buf)) = &mut app.ui.rename {
            if *ri == i {
                let r = ui.add(egui::TextEdit::singleline(buf).desired_width(f32::INFINITY));
                r.request_focus();
                let done = r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                let name = buf.trim().to_string();
                if done {
                    if !name.is_empty() {
                        app.cfg.sessions[i].name = name;
                        app.save_cfg();
                    }
                    app.ui.rename = None;
                }
                continue;
            }
        }
        let on = i == app.cfg.active;
        let name = app.cfg.sessions[i].name.clone();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
        let hovered = ui.rect_contains_pointer(rect);
        if on || hovered {
            ui.painter().rect_filled(rect, 8.0, if on { CARD2 } else { CARD });
        }
        let running = running_id == Some(app.cfg.sessions[i].id);
        let right = if hovered || running { 34.0 } else { 8.0 };
        let text_rect = egui::Rect::from_min_max(rect.min + Vec2::new(10.0, 0.0), rect.max - Vec2::new(right, 0.0));
        let galley = ui.painter().layout_job({
            let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), egui::FontId::proportional(13.0), if on { TX } else { DIM });
            job.wrap = egui::text::TextWrapping::truncate_at_width(text_rect.width());
            job
        });
        ui.painter().galley(egui::pos2(text_rect.left(), rect.center().y - galley.size().y / 2.0), galley, TX);
        if running && !hovered {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), Vec2::splat(14.0))));
            spinner(&mut child);
        }
        let sid = app.cfg.sessions[i].id;
        let menu_open = ui.memory(|m| m.is_popup_open(egui::Id::new(("sess_menu", sid))));
        if hovered || menu_open {
            let br = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(BTN_H));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br));
            dropdown(&mut child, ("sess_menu", sid), RichText::new("⋯").size(14.0), "Дії із сесією", |ui| session_menu(app, ui, i, &name));
        }
        if resp.clicked() {
            switch = Some(i);
        }
        if resp.double_clicked() {
            app.ui.rename = Some((i, name.clone()));
        }
        resp.on_hover_text_at_pointer(format!("{} повідомл. · {}", app.cfg.sessions[i].history.iter().filter(|m| m.role == "user" && !m.auto).count(), short(&app.cfg.sessions[i].model, 30)))
            .context_menu(|ui| session_menu(app, ui, i, &name));
    }
    if let Some(i) = switch {
        if i != app.cfg.active {
            app.switch_session(i);
        }
    }
}

fn session_menu(app: &mut MkApp, ui: &mut egui::Ui, i: usize, name: &str) {
    if ui.button("✎ Перейменувати").clicked() {
        app.ui.rename = Some((i, name.to_string()));
        ui.close_menu();
    }
    if ui.button("⬇ Експорт у Markdown").clicked() {
        app.switch_session(i);
        app.export();
        ui.close_menu();
    }
    if ui.button("⌫ Очистити історію").clicked() {
        app.switch_session(i);
        app.clear_session();
        ui.close_menu();
    }
    if app.cfg.sessions.len() > 1 && ui.button(RichText::new("🗑 Видалити").color(RED)).clicked() {
        app.ui.confirm_delete = Some(i);
        ui.close_menu();
    }
}

/// Чи можна надіслати Enter (а не новий рядок).
fn consume_enter(ui: &egui::Ui, id: egui::Id) -> bool {
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
}

/// Маленька кнопка-іконка в композері.
fn tool_btn(ui: &mut egui::Ui, text: impl Into<RichText>, tip: &str) -> egui::Response {
    ghost(ui, text, tip)
}

pub fn composer(app: &mut MkApp, ctx: &egui::Context, actions: &mut Vec<Action>) {
    egui::TopBottomPanel::bottom("composer")
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(BG).inner_margin(Margin { left: 22.0, right: 22.0, top: 6.0, bottom: 14.0 }))
        .show(ctx, |ui| {
            let w = ui.available_width().min(780.0);
            let pad = (ui.available_width() - w) / 2.0;
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    // черга
                    if !app.queue.is_empty() {
                        let mut rm = None;
                        for (i, (_, q, _)) in app.queue.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(faint(format!("⏳ у черзі: {}", short(q, 80))));
                                if icon(ui, "✕", "Прибрати з черги").clicked() {
                                    rm = Some(i);
                                }
                            });
                        }
                        if let Some(i) = rm {
                            app.queue.remove(i);
                        }
                    }
                    // слеш-підказки
                    if app.input.starts_with('/') && !app.input.contains('\n') {
                        let q = app.input.split(' ').next().unwrap_or("").to_string();
                        let hits: Vec<_> = SLASH.iter().filter(|(c, _)| c.trim().starts_with(q.as_str())).collect();
                        if !hits.is_empty() {
                            egui::Frame::none().fill(CARD2).stroke(Stroke::new(1.0, LINE)).rounding(12.0).inner_margin(Margin::same(6.0)).show(ui, |ui| {
                                ui.set_width(w - 12.0);
                                for (c, d) in hits {
                                    let r = ui.horizontal(|ui| {
                                        ui.label(RichText::new(c.trim()).monospace().color(BLUE));
                                        ui.label(dim(*d));
                                    });
                                    if r.response.interact(Sense::click()).clicked() {
                                        app.input = c.to_string();
                                        app.ui.focus_input = true;
                                    }
                                }
                            });
                        }
                    }
                    // вкладення
                    if !app.attach.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            let mut rm = None;
                            for (i, p) in app.attach.iter().enumerate() {
                                let name = std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                                if chip(ui, format!("🖼 {}  ✕", short(&name, 24)), false).on_hover_text(p).clicked() {
                                    rm = Some(i);
                                }
                            }
                            if let Some(i) = rm {
                                app.attach.remove(i);
                            }
                        });
                    }
                    // план готовий → головна дія тут, під рукою
                    if app.can_execute_plan() {
                        let total = app.active().todos.len();
                        let open = app.active().todos.iter().filter(|t| t.status != TodoStatus::Done).count();
                        egui::Frame::none().fill(Color32::from_rgb(0x16, 0x1f, 0x2e)).stroke(Stroke::new(1.0, Color32::from_rgb(0x2a, 0x3c, 0x5c))).rounding(12.0).inner_margin(Margin::symmetric(12.0, 6.0)).show(ui, |ui| {
                            ui.set_width(w - 24.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("📋 План готовий: {open} з {total} кроків")).size(12.5).color(TX))
                                    .on_hover_text("Перевір план у панелі праворуч. Щоб змінити — просто напиши, що поправити.");
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if primary(ui, "▶ Виконати за планом").on_hover_text("Агент виконає всі кроки сам, з перевіркою збіркою/тестами").clicked() {
                                        actions.push(Action::ExecutePlan);
                                    }
                                    if icon(ui, "⚙", "Опції: ліміт раундів, режим по часу").clicked() {
                                        app.ui.complex = true;
                                    }
                                });
                            });
                        });
                        ui.add_space(6.0);
                    }
                    let id = egui::Id::new("composer_input");
                    let focused = ui.ctx().memory(|m| m.has_focus(id));
                    egui::Frame::none()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, if focused { Color32::from_rgb(0x4a, 0x4f, 0x5c) } else { LINE }))
                        .rounding(18.0)
                        .inner_margin(Margin { left: 16.0, right: 10.0, top: 12.0, bottom: 8.0 })
                        .show(ui, |ui| {
                            ui.set_width(w - 26.0);
                            let send_now = consume_enter(ui, id);
                            // ↑ у порожньому полі — повернути останній запит
                            let has_focus = ui.ctx().memory(|m| m.has_focus(id));
                            if has_focus && app.input.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                                if let Some(m) = app.active().history.iter().rev().find(|m| m.role == "user" && !m.auto) {
                                    app.input = super::chat::visible_user_text(&m.content.as_text()).to_string();
                                }
                            }
                            let hint = if app.is_running() {
                                "Агент працює — нове повідомлення стане в чергу…"
                            } else if app.ui.autonomous {
                                "Опиши задачу — спершу складу план, потім виконаю його автономно…"
                            } else {
                                "Напиши задачу…  ( / — команди )"
                            };
                            let r = ui.add(
                                egui::TextEdit::multiline(&mut app.input)
                                    .id(id)
                                    .frame(false)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(RichText::new(hint).color(FAINT))
                                    .font(egui::TextStyle::Body),
                            );
                            if app.ui.focus_input {
                                r.request_focus();
                                app.ui.focus_input = false;
                            }
                            if send_now {
                                app.submit(ctx);
                            }
                            // drag-drop: картинки — вкладення, інші файли — шлях у текст
                            let dropped: Vec<String> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.as_ref().map(|p| p.to_string_lossy().to_string())).collect());
                            for p in dropped {
                                if crate::openai::image_mime(&p).is_some() {
                                    app.attach.push(p);
                                } else {
                                    app.input.push_str(&p);
                                }
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if tool_btn(ui, RichText::new("📎").color(DIM), "Прикріпити зображення (або перетягни файл у вікно)").clicked() {
                                    app.attach_files();
                                }
                                let cwd = app.active().cwd_path();
                                let folder = cwd.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| cwd.display().to_string());
                                if tool_btn(ui, RichText::new(format!("📁 {}", short(&folder, 18))).color(DIM), &format!("Папка проєкту: {}\nклік — змінити", cwd.display())).clicked() {
                                    actions.push(Action::PickFolder);
                                }
                                let ask = app.cfg.permission == Permission::Ask;
                                let (t, c, tip) = if ask {
                                    ("🔒 Питати", YELLOW, "Режим Ask: bash/write/edit питають дозволу.\nклік — Auto (агент діє сам)")
                                } else {
                                    ("⚡ Авто", DIM, "Режим Auto: агент діє сам, без підтверджень.\nклік — Ask (питати перед змінами)")
                                };
                                if tool_btn(ui, RichText::new(t).color(c), tip).clicked() {
                                    app.cfg.permission = if ask { Permission::Auto } else { Permission::Ask };
                                    app.save_cfg();
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let running = app.is_running();
                                    if running {
                                        let r = ui.add(egui::Button::new(RichText::new("■").color(TX).size(13.0)).fill(Color32::from_rgb(0x4a, 0x26, 0x30)).rounding(16.0).min_size(Vec2::splat(32.0)));
                                        if r.on_hover_text("Зупинити (Esc)").clicked() {
                                            actions.push(Action::Stop);
                                        }
                                    } else {
                                        let empty = app.input.trim().is_empty() && app.attach.is_empty();
                                        let fill = if empty { CARD2 } else { ACC };
                                        let r = ui.add(egui::Button::new(RichText::new("➤").color(if empty { FAINT } else { Color32::from_rgb(0x14, 0x14, 0x14) }).size(14.0)).fill(fill).rounding(16.0).min_size(Vec2::splat(32.0)));
                                        if r.on_hover_text("Надіслати (Enter)").clicked() {
                                            app.submit(ctx);
                                        }
                                    }
                                    // автономний режим: перемикач + ⚙ з опціями
                                    if icon(ui, "⚙", "Опції автономної роботи").clicked() {
                                        app.ui.complex = true;
                                    }
                                    let on = app.ui.autonomous;
                                    let tip = if on {
                                        "Автономно: УВІМК.
Наступний запит → спершу план, потім кнопка «Виконати за планом».
клік — вимкнути (Ctrl+Enter)"
                                    } else {
                                        "Автономно: ВИМК.
клік — увімкнути: агент складе план, а потім виконає його сам до кінця (Ctrl+Enter)"
                                    };
                                    let r = if on {
                                        paint_btn(ui, RichText::new("⟳ Автономно").size(12.5).color(BLUE), BLUE, Some(Color32::from_rgb(0x18, 0x24, 0x3a)), Color32::from_rgb(0x1e, 0x2d, 0x48), Stroke::new(1.0, Color32::from_rgb(0x2f, 0x4a, 0x7a)), 8.0, 0.0)
                                    } else {
                                        ghost(ui, RichText::new("⟳ Автономно").color(DIM), "")
                                    };
                                    if r.on_hover_text(tip).clicked() {
                                        app.ui.autonomous = !on;
                                    }
                                });
                            });
                        });
                });
            });
        });
}

pub fn right_panel(app: &mut MkApp, ctx: &egui::Context) {
    egui::SidePanel::right("right")
        .resizable(true)
        .default_width(320.0)
        .width_range(280.0..=460.0)
        .frame(egui::Frame::none().fill(SIDE).stroke(Stroke::new(1.0, LINE)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let w = ui.available_width() / 4.0;
                let has_new_err = app.events.back().map(|e| e.kind == EvKind::Error).unwrap_or(false);
                for (tab, label) in [(Tab::Plan, "📋 План"), (Tab::Events, "📡 Події"), (Tab::System, "🖥 Система"), (Tab::Project, "📁 Проєкт")] {
                    let on = app.ui.tab == tab;
                    let mut text = RichText::new(label).size(12.0).color(if on { TX } else { FAINT });
                    if tab == Tab::Events && has_new_err && !on {
                        text = text.color(RED);
                    }
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), Sense::click());
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text.text(), egui::FontId::proportional(12.0), if on { TX } else if tab == Tab::Events && has_new_err { RED } else { FAINT });
                    if on {
                        ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(2.0, ACC));
                    }
                    if resp.clicked() {
                        app.ui.tab = tab;
                    }
                }
            });
            ui.add(egui::Separator::default().spacing(0.0));
            egui::ScrollArea::vertical().id_salt(("right", app.ui.tab as u8)).auto_shrink([false; 2]).stick_to_bottom(app.ui.tab == Tab::Events).show(ui, |ui| {
                egui::Frame::none().inner_margin(Margin::same(12.0)).show(ui, |ui| match app.ui.tab {
                    Tab::Plan => plan_tab(app, ui),
                    Tab::Events => events_tab(app, ui),
                    Tab::System => super::system::show(app, ui),
                    Tab::Project => project_tab(app, ui),
                });
            });
        });
}

fn plan_tab(app: &mut MkApp, ui: &mut egui::Ui) {
    let todos = app.active().todos.clone();
    let running_here = app.running_here();
    if todos.is_empty() {
        ui.add_space(8.0);
        ui.label(bold("План порожній", 14.0));
        ui.label(dim("Увімкни «Автономно» в полі вводу: агент спершу складе план, ти його перевіриш, а потім він виконає все сам."));
        ui.add_space(6.0);
        if !app.is_running() && chip(ui, RichText::new("⟳ Увімкнути автономний режим").color(BLUE), app.ui.autonomous).clicked() {
            app.ui.autonomous = true;
            app.ui.focus_input = true;
        }
    } else {
        let done = todos_done(&todos);
        ui.horizontal(|ui| {
            ui.label(bold("План роботи", 14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(faint(format!("{done}/{} виконано", todos.len())));
            });
        });
        bar(ui, done as f32 / todos.len() as f32, ui.available_width(), 4.0, if done == todos.len() { GREEN } else { YELLOW });
        ui.add_space(6.0);
        let mut remove = None;
        for (i, t) in todos.iter().enumerate() {
            let (ic, col, stroke) = match t.status {
                TodoStatus::Done => ("✓", GREEN, LINE),
                TodoStatus::InProgress => (if running_here { "◐" } else { "●" }, YELLOW, GREEN),
                TodoStatus::Pending => ("○", FAINT, LINE),
            };
            let r = egui::Frame::none()
                .fill(CARD)
                .stroke(Stroke::new(if t.status == TodoStatus::InProgress { 1.5 } else { 1.0 }, stroke))
                .rounding(12.0)
                .inner_margin(Margin::symmetric(12.0, 9.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(ic).color(col).size(15.0));
                        let txt = RichText::new(&t.text).size(12.5).color(if t.status == TodoStatus::Done { FAINT } else { TX });
                        ui.add(egui::Label::new(if t.status == TodoStatus::Done { txt.strikethrough() } else { txt }).wrap());
                    });
                })
                .response;
            r.context_menu(|ui| {
                if ui.button("🗑 Прибрати з плану").clicked() {
                    remove = Some(i);
                    ui.close_menu();
                }
            });
        }
        if let Some(i) = remove {
            if !running_here {
                app.active_mut().todos.remove(i);
                app.save_active();
            }
        }
    }
    ui.add_space(8.0);
    if running_here {
        ui.label(faint("Під час роботи план веде агент. Зміни — після зупинки."));
        return;
    }
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut app.ui.plan_input).hint_text("+ Додати крок у план… (Enter)").desired_width(ui.available_width() - 36.0));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (enter || chip(ui, "+", false).clicked()) && !app.ui.plan_input.trim().is_empty() {
            let t = std::mem::take(&mut app.ui.plan_input).trim().to_string();
            app.add_plan_item(t);
        }
    });
    if !todos.is_empty() && !app.is_running() && todos_done(&todos) < todos.len() {
        ui.add_space(6.0);
        ui.label(faint("Кнопка «▶ Виконати за планом» — над полем вводу."));
    }
}

fn events_tab(app: &mut MkApp, ui: &mut egui::Ui) {
    if app.events.is_empty() {
        ui.label(dim("Тут з'являться виклики тулів, зміни плану, стиснення контексту й помилки."));
        return;
    }
    ui.horizontal(|ui| {
        ui.label(faint(format!("{} подій", app.events.len())));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon(ui, "очистити", "Очистити журнал").clicked() {
                app.events.clear();
            }
        });
    });
    for e in &app.events {
        let c = match e.kind {
            EvKind::Tool => BLUE,
            EvKind::Plan => YELLOW,
            EvKind::Error => RED,
            EvKind::Info => GREEN,
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new("●").color(c).size(9.0));
            ui.label(faint(&e.time));
            ui.add(egui::Label::new(RichText::new(&e.text).size(12.0).color(DIM)).wrap());
        });
    }
}

fn project_tab(app: &mut MkApp, ui: &mut egui::Ui) {
    let cwd = app.project.cwd.clone();
    ui.label(faint("ПАПКА ПРОЄКТУ"));
    ui.add(egui::Label::new(RichText::new(cwd.display().to_string()).monospace().size(12.0).color(TX)).wrap());
    ui.horizontal(|ui| {
        if chip(ui, "📁 Змінити…", false).clicked() {
            app.pick_folder();
        }
        if chip(ui, "↗ Відкрити", false).clicked() {
            super::open_path(&cwd);
        }
        if icon(ui, "⟳", "Пересканувати").clicked() {
            app.rescan_project();
        }
    });
    ui.add_space(12.0);
    ui.label(faint("ІНСТРУКЦІЇ ПРОЄКТУ"));
    match app.project.agents.clone() {
        Some((path, _, full)) => {
            ui.label(dim(format!("{} · {} симв. (у промпт ≤ {})", path.file_name().unwrap_or_default().to_string_lossy(), full, crate::project::AGENTS_CAP)));
            if chip(ui, "✏ Відкрити", false).clicked() {
                super::open_path(&path);
            }
        }
        None => {
            ui.label(dim("AGENTS.md не знайдено. Опиши в ньому стек, команди збірки/тестів і правила — агент читатиме його щоходу."));
            if chip(ui, "+ Створити AGENTS.md", false).clicked() {
                let p = cwd.join("AGENTS.md");
                match std::fs::write(&p, crate::project::AGENTS_TEMPLATE) {
                    Ok(_) => {
                        app.rescan_project();
                        super::open_path(&p);
                    }
                    Err(e) => app.toast(format!("Не вдалося створити: {e}")),
                }
            }
        }
    }
    ui.add_space(12.0);
    ui.label(faint("СКАЙЛИ"));
    ui.label(dim("У промпт іде лише назва й опис; повний SKILL.md агент читає сам, коли потрібно."));
    if app.project.skills.is_empty() {
        ui.label(faint("Немає. Поклади <назва>/SKILL.md у .mk/skills/ проєкту або в глобальну папку."));
    }
    for s in app.project.skills.clone() {
        egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(10.0).inner_margin(Margin::symmetric(10.0, 7.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(if s.global { "🌍" } else { "⧉" });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(bold(&s.name, 12.5));
                    ui.add(egui::Label::new(faint(&s.description)).wrap());
                });
            });
        })
        .response
        .interact(Sense::click())
        .on_hover_text("Клік — відкрити SKILL.md")
        .clicked()
        .then(|| super::open_path(&s.path));
    }
    ui.horizontal(|ui| {
        if chip(ui, "📂 .mk/skills", false).clicked() {
            let d = cwd.join(".mk").join("skills");
            let _ = std::fs::create_dir_all(&d);
            super::open_path(&d);
        }
        if chip(ui, "🌍 глобальні", false).clicked() {
            let d = crate::project::global_skills_dir();
            let _ = std::fs::create_dir_all(&d);
            super::open_path(&d);
        }
    });
}

pub fn short(s: &str, n: usize) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() <= n {
        s
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}
