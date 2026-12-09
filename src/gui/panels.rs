//! Панелі: сайдбар, топбар, рядок стану, композер, права панель.
//! Принцип: на екрані лише головне, деталі — за наведенням або кліком.
use super::theme::*;
use super::{Action, Conn, EvKind, DamaskApp, Tab};
use crate::agent::{todos_done, TodoStatus};
use crate::config::{Permission, ThinkingLevel};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Rounding, Sense, Stroke, Vec2};

pub const TOP_BAR_H: f32 = 48.0;

fn slash() -> [(&'static str, &'static str); 13] {
    [
        ("/compact", l!("compact the context now", "стиснути контекст зараз")),
        ("/context", l!("inspect context window usage", "інспектор вікна контексту")),
        ("/orchestra", l!("multi-agent Orchestra mode (DAG & workers)", "мультиагентний режим Оркестратора (DAG і воркери)")),
        ("/diff", l!("inspect git diff of project changes", "переглянути git diff змін у проєкті")),
        ("/fork", l!("branch / fork current session", "розгалужити поточну сесію")),
        ("/clear", l!("clear the session history", "очистити історію сесії")),
        ("/retry", l!("retry the last request", "повторити останній запит")),
        ("/undo", l!("undo file changes from the last request", "відкотити зміни файлів останнього запиту")),
        ("/model ", l!("change the session model", "змінити модель сесії")),
        ("/think ", l!("thinking: none · low · medium · high", "мислення: none · low · medium · high")),
        ("/cwd", l!("choose the project folder", "вибрати папку проєкту")),
        ("/export", l!("export the session to Markdown", "експорт сесії в Markdown")),
        ("/complex ", l!("autonomous work: plan → run", "автономна робота: план → виконання")),
    ]
}

fn think_short(l: ThinkingLevel) -> &'static str {
    match l {
        ThinkingLevel::None => l!("no thinking", "без мислення"),
        ThinkingLevel::Low => l!("thinking: low", "мислення: низьке"),
        ThinkingLevel::Medium => l!("thinking: medium", "мислення: середнє"),
        ThinkingLevel::High => l!("thinking: high", "мислення: високе"),
    }
}

/// Кнопка стану підключення: ● Damask · qwen3 — клік відкриває «Підключення до ШІ».
pub fn conn_button(app: &mut DamaskApp, ui: &mut egui::Ui, narrow: bool) {
    let (col, text) = match &app.conn {
        Conn::Online if narrow => (GREEN, short(&app.active().model, 16)),
        Conn::Online => (GREEN, format!("{} · {}", app.server_name(), short(&app.active().model, 26))),
        Conn::Offline(_) if narrow && !app.scanning => (RED, l!("connect AI", "підключити ШІ").to_string()),
        Conn::Checking => (YELLOW, l!("checking connection…", "перевіряю з'єднання…").to_string()),
        Conn::Offline(_) if app.scanning => (YELLOW, l!("looking for local AI…", "шукаю локальний ШІ…").to_string()),
        Conn::Offline(_) => (RED, l!("AI not connected — connect", "ШІ не підключено — підключити").to_string()),
    };
    let tip = match &app.conn {
        Conn::Online => lf!("{}\nmodels on server: {}\nclick — change server or model", "{}\nмоделей на сервері: {}\nклік — змінити сервер або модель", app.cfg.api.base_url, app.models.len()),
        Conn::Offline(e) => lf!("{}\n{}\nclick — find and connect", "{}\n{}\nклік — знайти й підключити", app.cfg.api.base_url, short(e, 120)),
        Conn::Checking => app.cfg.api.base_url.clone(),
    };
    let checking = matches!(app.conn, Conn::Checking) || app.scanning;
    let text_col = if col == GREEN { TX } else { col };
    let max_text_w = (ui.available_width() - 52.0).clamp(60.0, 320.0);
    let galley = ui.painter().layout_job({
        let mut job = egui::text::LayoutJob::simple_singleline(text, egui::FontId::proportional(12.5), text_col);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_w);
        job
    });
    let total_w = 10.0 + 8.0 + 7.0 + galley.size().x + 7.0 + 10.0 + 10.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, BTN_H), Sense::click());
    if ui.is_rect_visible(rect) {
        let hov = resp.hovered();
        let bg = if hov { HOVER } else { CARD };
        let stroke = Stroke::new(1.0, if hov { LINE_HI } else { LINE });
        ui.painter().rect(rect, 8.0, bg, stroke);
        let cy = rect.center().y;
        let dot_cx = rect.left() + 10.0 + 4.0;
        if checking {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(egui::pos2(dot_cx, cy), Vec2::splat(10.0))));
            spinner(&mut child);
        } else {
            ui.painter().circle_filled(egui::pos2(dot_cx, cy), 3.5, col);
        }
        let text_x = rect.left() + 10.0 + 8.0 + 7.0;
        ui.painter().galley(egui::pos2(text_x, cy - galley.size().y / 2.0), galley, text_col);
        chevron(ui.painter(), egui::pos2(rect.right() - 15.0, cy), FAINT);
    }
    let resp = resp.on_hover_text(tip);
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

pub fn top_bar(app: &mut DamaskApp, ctx: &egui::Context) {
    egui::TopBottomPanel::top("top")
        .exact_height(TOP_BAR_H)
        .frame(egui::Frame::none().fill(BG).inner_margin(Margin::symmetric(16.0, 0.0)))
        .show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, LINE_SOFT));
            // прогрес плану — тонка смуга вгорі
            let todos = &app.active().todos;
            if !todos.is_empty() {
                let frac = todos_done(todos) as f32 / todos.len() as f32;
                let bar = egui::Rect::from_min_size(egui::pos2(r.left() - 16.0, r.top()), Vec2::new((r.width() + 32.0) * frac, 2.0));
                ui.painter().rect_filled(bar, Rounding::ZERO, if frac >= 1.0 { GREEN } else { ACC });
            }
            ui.horizontal_centered(|ui| {
                let narrow = ui.available_width() < 640.0;
                if app.ui.compact {
                    let tip = if app.ui.side_open { l!("Hide sessions", "Сховати сесії") } else { l!("Sessions and settings", "Сесії та налаштування") };
                    if icon(ui, "☰", tip).clicked() {
                        app.ui.side_open = !app.ui.side_open;
                    }
                    if !app.ui.side_open {
                        let mood = app.mood();
                        mascot(ui, 20.0, mood, &format!("Damask · {}", mood.label()));
                    }
                    ui.add_space(4.0);
                }
                let name = app.active().name.clone();
                let r = ui.add(egui::Label::new(bold(short(&name, if narrow { 16 } else { 40 }), 14.0)).sense(Sense::click())).on_hover_text(lf!("{name}\nDouble-click to rename", "{name}\nПодвійний клік — перейменувати"));
                if r.double_clicked() {
                    app.ui.rename = Some((app.cfg.active, name));
                }
                ui.add_space(8.0);
                conn_button(app, ui, narrow);
                // мислення — компактне меню
                let th = app.active().thinking;
                let col = if th == ThinkingLevel::None { FAINT } else { DIM };
                let think_text = if narrow { "✦".to_string() } else { format!("✦ {}", think_short(th)) };
                dropdown(ui, "think_menu", RichText::new(think_text).size(12.0).color(col), l!("Model reasoning depth for this session", "Глибина міркувань моделі для цієї сесії"), |ui| {
                    for l in ThinkingLevel::all() {
                        if ui.selectable_label(l == th, l.label()).clicked() {
                            app.active_mut().thinking = l;
                            app.save_cfg();
                        }
                    }
                    ui.separator();
                    ui.label(faint(l!("More thinking — more accurate, but slower.", "Більше мислення — точніше, але повільніше.")));
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let panel_tip = if app.cfg.show_right { l!("Hide panel (plan, events, system)", "Сховати панель (план, події, система)") } else { l!("Show panel: plan, events, system, project", "Показати панель: план, події, система, проєкт") };
                    if icon(ui, "◧", panel_tip).clicked() {
                        app.cfg.show_right = !app.cfg.show_right;
                        app.save_cfg();
                    }
                    if let Some(r) = &app.run {
                        if r.session_id == app.active().id {
                            ui.label(RichText::new(fmt_dur(r.started.elapsed().as_secs())).color(GREEN).size(12.0));
                        }
                    }
                    // контекст: клікабельна компактна пігулка з прогрес-баром
                    let id = app.active().id;
                    let (used, tps) = app.usage.get(&id).copied().unwrap_or((app.active().approx_tokens(), 0.0));
                    let ctxw = app.cfg.api.ctx_tokens.max(1);
                    let frac = used as f32 / ctxw as f32;
                    let pct = (frac * 100.0).clamp(0.0, 999.0);
                    let col = if used == 0 { FAINT } else { load_color(pct) };
                    let text_col = if used == 0 { FAINT } else { DIM };
                    let galley = if !narrow {
                        Some(ui.painter().layout_no_wrap(format!("{pct:.0}%"), egui::FontId::proportional(11.0), text_col))
                    } else {
                        None
                    };
                    let pill_w = 10.0 + 38.0 + galley.as_ref().map(|g| 7.0 + g.size().x).unwrap_or(0.0) + 10.0;
                    let (rect, pill_resp) = ui.allocate_exact_size(Vec2::new(pill_w, BTN_H), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let hov = pill_resp.hovered();
                        let bg = if hov { HOVER } else { CARD };
                        let stroke = Stroke::new(1.0, if hov { LINE_HI } else { LINE });
                        ui.painter().rect(rect, 8.0, bg, stroke);
                        let cy = rect.center().y;
                        let bar_r = egui::Rect::from_min_size(egui::pos2(rect.left() + 10.0, cy - 2.0), Vec2::new(38.0, 4.0));
                        ui.painter().rect_filled(bar_r, 2.0, LINE);
                        if used > 0 {
                            let mut f = bar_r;
                            f.set_width(bar_r.width() * frac.clamp(0.0, 1.0));
                            ui.painter().rect_filled(f, 2.0, col);
                        }
                        if let Some(g) = galley {
                            ui.painter().galley(egui::pos2(bar_r.right() + 7.0, cy - g.size().y / 2.0), g, text_col);
                        }
                    }
                    let speed = if tps > 0.0 { lf!("\nspeed: {tps:.0} tok/s", "\nшвидкість: {tps:.0} ток/с") } else { String::new() };
                    let ctx_tip = lf!(
                        "Context: {} / {} tokens ({:.0}%){speed}\nAt 75% old tool outputs are compacted automatically.\nClick for Context Inspector (/context)",
                        "Контекст: {} / {} токенів ({:.0}%){speed}\nНа 75% старі виводи тулів стискаються автоматично.\nКлік — Інспектор контексту (/context)",
                        fmt_tokens(used),
                        fmt_tokens(ctxw),
                        pct
                    );
                    if pill_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if pill_resp.on_hover_text(ctx_tip).clicked() {
                        app.ui.context_modal = true;
                    }
                    // кнопка Оркестратора
                    let orch_busy = app.orch.running || app.orch.planning;
                    let orch_label = if narrow { "🎼".to_string() } else if orch_busy { l!("🎼 Running…", "🎼 Працює…").to_string() } else { l!("🎼 Orchestra", "🎼 Оркестратор").to_string() };
                    let orch_btn = if orch_busy {
                        paint_btn(ui, RichText::new(orch_label).size(12.0).color(BLUE), BLUE, Some(Color32::from_rgb(0x18, 0x24, 0x3a)), Color32::from_rgb(0x1e, 0x2d, 0x48), Stroke::new(1.0, Color32::from_rgb(0x2f, 0x4a, 0x7a)), 8.0, 0.0)
                    } else {
                        chip(ui, orch_label, app.ui.orchestra)
                    };
                    if orch_btn.on_hover_text(l!("Multi-agent Orchestra: DAG planning, parallel workers & auto-verify (/orchestra)", "Мультиагентний Оркестратор: DAG-планування, паралельні воркери й автоперевірка (/orchestra)")).clicked() {
                        app.ui.orchestra = true;
                    }
                });
            });
        });
}

pub fn status_bar(app: &mut DamaskApp, ctx: &egui::Context) {
    egui::TopBottomPanel::bottom("status")
        .exact_height(24.0)
        .frame(egui::Frame::none().fill(SIDE).inner_margin(Margin::symmetric(14.0, 0.0)).stroke(Stroke::new(1.0, LINE_SOFT)))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if let Some(r) = &app.run {
                    spinner(ui);
                    let n = ((ui.available_width() - 160.0) / 7.0).clamp(12.0, 70.0) as usize;
                    ui.label(RichText::new(short(&r.status, n)).size(11.5).color(DIM));
                }
                if !app.queue.is_empty() {
                    ui.label(RichText::new(lf!("queue: {}", "черга: {}", app.queue.len())).color(YELLOW).size(11.5));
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
                            tip.push_str(&lf!("\n{} · {}% · {}°C · {:.0} W", "\n{} · {}% · {}°C · {:.0} Вт", g.name, g.util, g.temp, g.power_w));
                        }
                        tip.push_str(l!("\nclick — monitoring and local models", "\nклік — моніторинг і локальні моделі"));
                        let r = ui.add(egui::Label::new(RichText::new(text).size(11.5).color(col)).sense(Sense::click())).on_hover_text(tip);
                        if r.clicked() {
                            app.cfg.show_right = true;
                            app.ui.tab = Tab::System;
                        }
                    }
                    if !app.cfg.mcp_servers.is_empty() {
                        let ok = app.mcp_status.iter().filter(|m| m.tools > 0).count();
                        let mut tip: Vec<String> = app.mcp_status.iter().map(|m| format!("{}: {}", m.name, if m.tools > 0 { lf!("{} tools", "{} тулів", m.tools) } else if let Some(e) = &m.error { short(e, 60) } else { l!("pending", "очікує").into() })).collect();
                        tip.push(l!("Click to manage MCP servers", "Клік — керувати MCP-серверами").into());
                        let r = ui.add(egui::Label::new(faint(format!("MCP {ok}/{}", app.cfg.mcp_servers.len()))).sense(Sense::click()));
                        if r.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if r.on_hover_text(tip.join("\n")).clicked() {
                            app.ui.settings = true;
                            app.ui.settings_page = 2;
                        }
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
fn group_label(g: usize) -> &'static str {
    match g {
        0 => l!("Today", "Сьогодні"),
        1 => l!("Yesterday", "Вчора"),
        2 => l!("Previous 7 days", "Останні 7 днів"),
        3 => l!("Previous 30 days", "Останні 30 днів"),
        _ => l!("Older", "Раніше"),
    }
}

pub fn sidebar(app: &mut DamaskApp, ctx: &egui::Context) {
    egui::SidePanel::left("side")
        .resizable(false)
        .exact_width(264.0)
        .frame(egui::Frame::none().fill(SIDE).stroke(Stroke::new(1.0, LINE_SOFT)))
        .show(ctx, |ui| {
            egui::Frame::none().inner_margin(Margin { left: 14.0, right: 14.0, top: 12.0, bottom: 6.0 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mood = app.mood();
                    mascot(ui, 26.0, mood, &format!("Damask · {}", mood.label()));
                    ui.add_space(2.0);
                    ui.label(bold("Damask", 14.5));
                    ui.label(RichText::new("Harness").size(14.5).color(DIM));
                });
                ui.add_space(10.0);
                let r = ui.add(
                    egui::Button::new(RichText::new(l!("✎  New session", "✎  Нова сесія")).size(13.0).color(TX))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .rounding(8.0)
                        .min_size(Vec2::new(ui.available_width(), 34.0)),
                );
                if r.on_hover_text("Ctrl+T").clicked() {
                    app.new_session();
                }
                if app.cfg.sessions.len() > 6 {
                    ui.add_space(6.0);
                    ui.add(egui::TextEdit::singleline(&mut app.ui.session_q).hint_text(l!("⌕  Search sessions", "⌕  Пошук сесій")).desired_width(f32::INFINITY));
                }
            });
            egui::TopBottomPanel::bottom("side_foot").frame(egui::Frame::none().inner_margin(Margin::symmetric(10.0, 8.0))).show_separator_line(false).show_inside(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().hline(egui::Rangef::new(r.left() - 10.0, r.right() + 10.0), r.top() - 7.5, Stroke::new(1.0, LINE_SOFT));
                ui.horizontal(|ui| {
                    if side_link(ui, l!("⚙  Settings", "⚙  Налаштування")).clicked() {
                        app.ui.settings = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon(ui, "🖥", l!("System: PC monitoring and local models", "Система: моніторинг ПК і локальні моделі")).clicked() {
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

fn session_list(app: &mut DamaskApp, ui: &mut egui::Ui) {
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
                ui.label(RichText::new(group_label(g)).size(11.0).color(FAINT));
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
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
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
            dots_menu(&mut child, ("sess_menu", sid), l!("Session actions", "Дії із сесією"), |ui| session_menu(app, ui, i, &name));
        }
        if resp.clicked() {
            switch = Some(i);
        }
        if resp.double_clicked() {
            app.ui.rename = Some((i, name.clone()));
        }
        resp.on_hover_text_at_pointer(lf!("{} msgs · {}", "{} повідомл. · {}", app.cfg.sessions[i].history.iter().filter(|m| m.role == "user" && !m.auto).count(), short(&app.cfg.sessions[i].model, 30)))
            .context_menu(|ui| session_menu(app, ui, i, &name));
    }
    if let Some(i) = switch {
        app.ui.side_open = false;
        app.ui.plan_edit = None;
        if i != app.cfg.active {
            app.switch_session(i);
        }
    }
}

fn session_menu(app: &mut DamaskApp, ui: &mut egui::Ui, i: usize, name: &str) {
    if ui.button(l!("✎ Rename", "✎ Перейменувати")).clicked() {
        app.ui.rename = Some((i, name.to_string()));
        ui.close_menu();
    }
    if ui.button(l!("⑂ Fork session", "⑂ Розгалужити сесію")).clicked() {
        if i != app.cfg.active {
            app.switch_session(i);
        }
        app.fork_session();
        ui.close_menu();
    }
    if ui.button(l!("⬇ Export to Markdown", "⬇ Експорт у Markdown")).clicked() {
        app.switch_session(i);
        app.export();
        ui.close_menu();
    }
    if ui.button(l!("⌫ Clear history", "⌫ Очистити історію")).clicked() {
        app.switch_session(i);
        app.clear_session();
        ui.close_menu();
    }
    if app.cfg.sessions.len() > 1 && ui.button(RichText::new(l!("🗑 Delete", "🗑 Видалити")).color(RED)).clicked() {
        app.ui.confirm_delete = Some(i);
        ui.close_menu();
    }
}

/// Підказки поля вводу: (повний текст після вибору, мітка, опис).
fn suggestions(app: &DamaskApp) -> Vec<(String, String, String)> {
    let input = &app.input;
    if input.contains('\n') {
        return Vec::new();
    }
    if input.starts_with('/') {
        let q = input.split(' ').next().unwrap_or("");
        if input.contains(' ') {
            return Vec::new(); // уже пишуться аргументи
        }
        let mut out: Vec<(String, String, String)> = slash().iter().filter(|(c, _)| c.trim().starts_with(q)).map(|&(c, d)| (c.to_string(), c.trim().to_string(), d.to_string())).collect();
        for c in &app.project.commands {
            let name = format!("/{}", c.name);
            if name.starts_with(q) && !out.iter().any(|o| o.1 == name) {
                let desc = if c.description.is_empty() { l!("custom command", "власна команда").to_string() } else { c.description.clone() };
                out.push((format!("{name} "), name, format!("{desc}{}", if c.global { l!(" · global", " · глобальна") } else { "" })));
            }
        }
        return out;
    }
    // @-згадка: останнє слово, що починається з @
    if input.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    let start = input.char_indices().rev().find(|(_, c)| c.is_whitespace()).map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
    let Some(q) = input[start..].strip_prefix('@') else { return Vec::new() };
    let files = app.project.files.lock().map(|f| f.clone()).unwrap_or_default();
    crate::project::match_files(&files, q, 8)
        .into_iter()
        .filter(|f| f.as_str() != q)
        .map(|f| (format!("{}@{f} ", &input[..start]), format!("@{}", f.rsplit('/').next().unwrap_or(f)), f.clone()))
        .collect()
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

pub fn composer(app: &mut DamaskApp, ctx: &egui::Context, actions: &mut Vec<Action>) {
    egui::TopBottomPanel::bottom("composer")
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(BG).inner_margin(if ctx.screen_rect().width() < 700.0 { Margin { left: 20.0, right: 20.0, top: 6.0, bottom: 10.0 } } else { Margin { left: 22.0, right: 22.0, top: 6.0, bottom: 14.0 } }))
        .show(ctx, |ui| {
            let w = ui.available_width().min(780.0);
            let tight = w < 520.0;
            let pad = (ui.available_width() - w) / 2.0;
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    // підказки: /команди (вбудовані й власні) та @файли проєкту
                    let sugg = suggestions(app);
                    if !sugg.is_empty() {
                        app.ui.suggest_sel = app.ui.suggest_sel.min(sugg.len() - 1);
                        let id = egui::Id::new("composer_input");
                        let focused = ui.ctx().memory(|m| m.has_focus(id));
                        // точно набрана команда без аргументів — Enter виконує, а не підставляє
                        let exact = sugg.len() == 1 && sugg[0].0.trim() == app.input.trim();
                        let (down, up, accept) = if focused {
                            ui.input_mut(|i| {
                                (
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) || (!exact && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)),
                                )
                            })
                        } else {
                            (false, false, false)
                        };
                        if down {
                            app.ui.suggest_sel = (app.ui.suggest_sel + 1).min(sugg.len() - 1);
                        }
                        if up {
                            app.ui.suggest_sel = app.ui.suggest_sel.saturating_sub(1);
                        }
                        let mut pick: Option<String> = if accept { Some(sugg[app.ui.suggest_sel].0.clone()) } else { None };
                        egui::Frame::none().fill(CARD2).stroke(Stroke::new(1.0, LINE)).rounding(12.0).inner_margin(Margin::same(5.0)).show(ui, |ui| {
                            ui.set_width(w - 10.0);
                            for (k, (insert, label, desc)) in sugg.iter().enumerate() {
                                let on = k == app.ui.suggest_sel;
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
                                let p = ui.painter();
                                if on || resp.hovered() {
                                    p.rect_filled(rect, 7.0, if on { HOVER2 } else { HOVER });
                                }
                                let lg = p.layout_no_wrap(label.clone(), egui::FontId::new(12.5, bold_family()), BLUE);
                                let lw = lg.size().x;
                                p.galley(egui::pos2(rect.left() + 10.0, rect.center().y - lg.size().y / 2.0), lg, BLUE);
                                let dg = p.layout_no_wrap(short(desc, 70), egui::FontId::proportional(12.0), DIM);
                                p.galley(egui::pos2(rect.left() + 24.0 + lw, rect.center().y - dg.size().y / 2.0), dg, DIM);
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    pick = Some(insert.clone());
                                }
                            }
                            ui.label(faint(l!("↑↓ select · Tab/Enter — insert", "↑↓ вибір · Tab/Enter — вставити")));
                        });
                        if let Some(text) = pick {
                            app.input = text;
                            app.ui.suggest_sel = 0;
                            app.ui.focus_input = true;
                            // курсор у кінець вставленого тексту
                            let len = app.input.chars().count();
                            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
                                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(len))));
                                st.store(ui.ctx(), id);
                            }
                        }
                    } else {
                        app.ui.suggest_sel = 0;
                    }
                    // вкладення
                    if !app.attach.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                            let mut rm = None;
                            for (i, p) in app.attach.iter().enumerate() {
                                let name = std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                                let tex = app.get_image_tex(ui.ctx(), p);
                                let resp = egui::Frame::none()
                                    .fill(CARD)
                                    .stroke(Stroke::new(1.0, LINE))
                                    .rounding(9.0)
                                    .inner_margin(Margin::symmetric(6.0, 3.0))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            if let Some((tex, [w, h])) = tex {
                                                if w > 0 && h > 0 {
                                                    let scale = (26.0 / w as f32).min(26.0 / h as f32);
                                                    let sz = Vec2::new((w as f32 * scale).max(6.0), (h as f32 * scale).max(6.0));
                                                    ui.add(egui::Image::new((tex.id(), sz)).rounding(4.0));
                                                } else {
                                                    ui.label("🖼");
                                                }
                                            } else {
                                                ui.label("🖼");
                                            }
                                            ui.label(RichText::new(short(&name, 24)).size(12.0).color(DIM));
                                            if icon(ui, "✕", l!("Remove attachment", "Прибрати вкладення")).clicked() {
                                                rm = Some(i);
                                            }
                                        });
                                    })
                                    .response;
                                resp.on_hover_text(p);
                            }
                            if let Some(i) = rm {
                                app.attach.remove(i);
                            }
                        });
                        ui.add_space(4.0);
                    }
                    // план готовий → головна дія тут, під рукою
                    if app.can_execute_plan() && !(app.cfg.show_right && app.ui.tab == Tab::Plan) {
                        let total = app.active().todos.len();
                        let open = app.active().todos.iter().filter(|t| t.status != TodoStatus::Done).count();
                        egui::Frame::none().fill(Color32::from_rgb(0x16, 0x1f, 0x2e)).stroke(Stroke::new(1.0, Color32::from_rgb(0x2a, 0x3c, 0x5c))).rounding(12.0).inner_margin(Margin::symmetric(12.0, 6.0)).show(ui, |ui| {
                            ui.set_width(w - 24.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(if tight { lf!("📋 Plan {}/{total}", "📋 План {}/{total}", total - open) } else { lf!("📋 Plan: {} of {total} done", "📋 План: виконано {} з {total}", total - open) }).size(12.5).color(TX))
                                    .on_hover_text(l!("Review the plan in the right panel. To change it, just write what to fix.", "Перевір план у панелі праворуч. Щоб змінити — просто напиши, що поправити."));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if primary(ui, if tight { l!("▶ Run", "▶ Виконати") } else { l!("▶ Run plan", "▶ Виконати за планом") }).on_hover_text(l!("The agent will run all steps itself, checking with build/tests", "Агент виконає всі кроки сам, з перевіркою збіркою/тестами")).clicked() {
                                        actions.push(Action::ExecutePlan);
                                    }
                                    if icon(ui, "⚙", l!("Options: round limit, time mode", "Опції: ліміт раундів, режим по часу")).clicked() {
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
                            if has_focus && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V)) {
                                app.paste_clipboard_image();
                            }
                            if has_focus && app.input.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                                if let Some(m) = app.active().history.iter().rev().find(|m| m.role == "user" && !m.auto) {
                                    app.input = super::chat::visible_user_text(&m.content.as_text()).to_string();
                                }
                            }
                            let hint = if app.is_running() {
                                l!("Agent is working — a new message will be queued…", "Агент працює — нове повідомлення стане в чергу…")
                            } else if app.ui.autonomous {
                                l!("Describe the task — I'll make a plan first, then run it autonomously…", "Опиши задачу — спершу складу план, потім виконаю його автономно…")
                            } else {
                                l!("Write a task…   / — commands · @ — file", "Напиши задачу…   / — команди · @ — файл")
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
                                    append_path(&mut app.input, &p);
                                }
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if tool_btn(ui, RichText::new("📎").color(DIM), l!("Attach or paste (Ctrl+V) an image (or drag a file into the window)", "Прикріпити або вставити (Ctrl+V) зображення (або перетягни файл у вікно)")).clicked() {
                                    app.attach_files();
                                }
                                let cwd = app.active().cwd_path();
                                let folder = cwd.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| cwd.display().to_string());
                                let folder_text = if tight { "📁".to_string() } else { format!("📁 {}", short(&folder, 18)) };
                                if tool_btn(ui, RichText::new(folder_text).color(DIM), &lf!("Project folder: {}\nclick — change", "Папка проєкту: {}\nклік — змінити", cwd.display())).clicked() {
                                    actions.push(Action::PickFolder);
                                }
                                let ask = app.cfg.permission == Permission::Ask;
                                let (t, c, tip) = if ask {
                                    (if tight { "🔒" } else { l!("🔒 Ask", "🔒 Питати") }, YELLOW, l!("Ask mode: bash/write/edit ask for permission.\nclick — Auto (agent acts on its own)", "Режим Ask: bash/write/edit питають дозволу.\nклік — Auto (агент діє сам)"))
                                } else {
                                    (if tight { "⚡" } else { l!("⚡ Auto", "⚡ Авто") }, DIM, l!("Auto mode: agent acts on its own, no confirmations.\nclick — Ask (ask before changes)", "Режим Auto: агент діє сам, без підтверджень.\nклік — Ask (питати перед змінами)"))
                                };
                                if tool_btn(ui, RichText::new(t).color(c), tip).clicked() {
                                    app.cfg.permission = if ask { Permission::Auto } else { Permission::Ask };
                                    app.save_cfg();
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let running = app.is_running();
                                    if running {
                                        if stop_button(ui).on_hover_text(l!("Stop (Esc)", "Зупинити (Esc)")).clicked() {
                                            actions.push(Action::Stop);
                                        }
                                    } else {
                                        let ready = !(app.input.trim().is_empty() && app.attach.is_empty());
                                        let tip = if ready { l!("Send (Enter)", "Надіслати (Enter)") } else { l!("Write a task to send", "Напиши задачу, щоб надіслати") };
                                        if send_button(ui, ready).on_hover_text(tip).clicked() && ready {
                                            app.submit(ctx);
                                        }
                                    }
                                    // автономний режим: перемикач + ⚙ з опціями
                                    if icon(ui, "⚙", l!("Autonomous work options", "Опції автономної роботи")).clicked() {
                                        app.ui.complex = true;
                                    }
                                    let on = app.ui.autonomous;
                                    let tip = if on {
                                        l!(
                                            "Autonomous: ON.
Next request → a plan first, then the «Run plan» button.
click — turn off (Ctrl+Enter)",
                                            "Автономно: УВІМК.
Наступний запит → спершу план, потім кнопка «Виконати за планом».
клік — вимкнути (Ctrl+Enter)"
                                        )
                                    } else {
                                        l!(
                                            "Autonomous: OFF.
click — turn on: the agent will make a plan, then run it to the end on its own (Ctrl+Enter)",
                                            "Автономно: ВИМК.
клік — увімкнути: агент складе план, а потім виконає його сам до кінця (Ctrl+Enter)"
                                        )
                                    };
                                    let label = if tight { "⟳" } else { l!("⟳ Autonomous", "⟳ Автономно") };
                                    let r = if on {
                                        paint_btn(ui, RichText::new(label).size(12.5).color(TX), TX, Some(Color32::from_rgb(0x20, 0x27, 0x38)), HOVER2, Stroke::new(1.0, Color32::from_rgb(0x46, 0x52, 0x6e)), 8.0, 0.0)
                                    } else {
                                        ghost(ui, RichText::new(label).color(DIM), "")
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

pub fn right_panel(app: &mut DamaskApp, ctx: &egui::Context) {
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
                for (tab, label) in [(Tab::Plan, l!("📋 Plan", "📋 План")), (Tab::Events, l!("📡 Events", "📡 Події")), (Tab::System, l!("🖥 System", "🖥 Система")), (Tab::Project, l!("📁 Project", "📁 Проєкт"))] {
                    let on = app.ui.tab == tab;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), Sense::click());
                    let hov = resp.hovered();
                    if hov {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        if !on {
                            ui.painter().rect_filled(rect.shrink2(Vec2::new(4.0, 5.0)), 7.0, HOVER.linear_multiply(0.6));
                        }
                    }
                    let col = if on {
                        TX
                    } else if tab == Tab::Events && has_new_err {
                        RED
                    } else if hov {
                        DIM
                    } else {
                        FAINT
                    };
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(12.5), col);
                    if on {
                        ui.painter().hline(egui::Rangef::new(rect.left() + 10.0, rect.right() - 10.0), rect.bottom() - 1.0, Stroke::new(2.0, ACC_HI));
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

/// Кружок статусу кроку: порожній — чекає, жовтий — в роботі, зелений з галочкою — готово.
fn status_dot(ui: &mut egui::Ui, st: TodoStatus, live: bool, clickable: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), if clickable { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let c = rect.center();
    let hov = clickable && resp.hovered();
    match st {
        TodoStatus::Pending => {
            p.circle_stroke(c, 6.5, Stroke::new(1.4, if hov { DIM } else { FAINT }));
        }
        TodoStatus::InProgress => {
            p.circle_stroke(c, 6.5, Stroke::new(1.4, YELLOW.linear_multiply(0.45)));
            if live {
                let t = ui.input(|i| i.time) as f32;
                let pts: Vec<egui::Pos2> = (0..=12).map(|k| { let a = t * 4.0 + k as f32 / 12.0 * 2.2; c + egui::vec2(a.cos(), a.sin()) * 6.5 }).collect();
                p.add(egui::Shape::line(pts, Stroke::new(1.6, YELLOW)));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            }
            p.circle_filled(c, 3.0, YELLOW);
        }
        TodoStatus::Done => {
            p.circle_filled(c, 7.0, if hov { GREEN.linear_multiply(0.8) } else { GREEN });
            let st = Stroke::new(1.7, Color32::from_rgb(0x10, 0x1a, 0x12));
            p.line_segment([egui::pos2(c.x - 3.2, c.y + 0.2), egui::pos2(c.x - 0.8, c.y + 2.6)], st);
            p.line_segment([egui::pos2(c.x - 0.8, c.y + 2.6), egui::pos2(c.x + 3.4, c.y - 2.4)], st);
        }
    }
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn plan_tab(app: &mut DamaskApp, ui: &mut egui::Ui) {
    let todos = app.active().todos.clone();
    let running_here = app.running_here();
    let locked = running_here;
    let n = todos.len();
    let done = todos_done(&todos);
    // заголовок + прогрес
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(bold(l!("Plan", "План"), 14.0));
        if n > 0 {
            ui.label(faint(lf!("{done} of {n}", "{done} з {n}")));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if n > 0 && !locked {
                dots_menu(ui, "plan_menu", l!("Plan actions", "Дії з планом"), |ui| {
                    if done > 0 && ui.button(l!("Remove completed", "Прибрати виконані")).clicked() {
                        app.active_mut().todos.retain(|t| t.status != TodoStatus::Done);
                        app.save_active();
                    }
                    if done > 0 && ui.button(l!("Reset statuses", "Скинути статуси")).clicked() {
                        for t in &mut app.active_mut().todos {
                            t.status = TodoStatus::Pending;
                        }
                        app.save_active();
                    }
                    if ui.button(l!("Clear plan", "Очистити план")).clicked() {
                        app.active_mut().todos.clear();
                        app.save_active();
                    }
                });
            }
        });
    });
    if n > 0 {
        ui.add_space(2.0);
        bar(ui, done as f32 / n as f32, ui.available_width(), 3.0, if done == n { GREEN } else { ACC });
    }
    ui.add_space(10.0);
    if n == 0 {
        ui.label(dim(l!("For multi-step tasks the agent makes a plan itself and marks progress — it will show up here.", "Для задач із кількох кроків агент сам складає план і відмічає прогрес — він з'явиться тут.")));
        ui.add_space(4.0);
        ui.label(faint(l!("You can add steps manually — the agent will see and run them.", "Можеш додати кроки вручну — агент їх побачить і виконає.")));
        ui.add_space(10.0);
    }
    // кроки
    let mut op: Option<(usize, &str)> = None;
    if app.ui.plan_edit.as_ref().map(|(i, _)| *i >= n).unwrap_or(false) {
        app.ui.plan_edit = None;
    }
    let editing = app.ui.plan_edit.as_ref().map(|(i, _)| *i);
    for (i, t) in todos.iter().enumerate() {
        let active = t.status == TodoStatus::InProgress;
        let row = egui::Frame::none()
            .fill(if active { Color32::from_rgb(0x1d, 0x1f, 0x22) } else { Color32::TRANSPARENT })
            .stroke(if active { Stroke::new(1.0, Color32::from_rgb(0x4a, 0x41, 0x2a)) } else { Stroke::NONE })
            .rounding(10.0)
            .inner_margin(Margin::symmetric(8.0, 6.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let tip = match t.status {
                        TodoStatus::Pending => l!("Pending · click to mark «in progress»", "Чекає · клік — позначити «в роботі»"),
                        TodoStatus::InProgress => l!("In progress · click to mark done", "В роботі · клік — позначити виконаним"),
                        TodoStatus::Done => l!("Done · click to return to the plan", "Виконано · клік — повернути в план"),
                    };
                    let d = status_dot(ui, t.status, running_here, !locked);
                    if !locked && d.on_hover_text(tip).clicked() {
                        op = Some((i, "cycle"));
                    }
                    if editing == Some(i) {
                        let (_, buf) = app.ui.plan_edit.as_mut().unwrap();
                        let r = ui.add(egui::TextEdit::singleline(buf).desired_width(ui.available_width()).font(egui::FontId::proportional(12.5)));
                        if !r.has_focus() && !r.lost_focus() {
                            r.request_focus();
                        }
                        if r.lost_focus() {
                            op = Some((i, "save"));
                        }
                    } else {
                        let col = match t.status {
                            TodoStatus::Done => FAINT,
                            TodoStatus::InProgress => TX,
                            TodoStatus::Pending => Color32::from_rgb(0xc9, 0xce, 0xd8),
                        };
                        let txt = RichText::new(&t.text).size(12.5).color(col);
                        let txt = if t.status == TodoStatus::Done { txt.strikethrough() } else { txt };
                        let r = ui.add(egui::Label::new(txt).wrap().sense(Sense::click()));
                        if !locked && r.double_clicked() {
                            op = Some((i, "edit"));
                        }
                    }
                });
            });
        let rect = row.response.rect;
        // дії при наведенні — поверх правого краю рядка
        if !locked && editing != Some(i) && ui.rect_contains_pointer(rect) {
            let w = 82.0;
            let br = egui::Rect::from_min_size(egui::pos2(rect.right() - w - 4.0, rect.top() + 3.0), Vec2::new(w, 24.0));
            ui.painter().rect_filled(br, 7.0, CARD2);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(Layout::right_to_left(Align::Center)));
            child.spacing_mut().item_spacing.x = 0.0;
            for (ic, tip, what) in [("✕", l!("Remove", "Прибрати"), "del"), ("✎", l!("Edit (or double-click)", "Редагувати (або подвійний клік)"), "edit"), ("↓", l!("Down", "Нижче"), "down"), ("↑", l!("Up", "Вище"), "up")] {
                let (r, resp) = child.allocate_exact_size(Vec2::new(20.0, 24.0), Sense::click());
                if resp.hovered() {
                    child.painter().rect_filled(r.shrink(1.0), 5.0, HOVER2);
                    child.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                child.painter().text(r.center(), egui::Align2::CENTER_CENTER, ic, egui::FontId::proportional(12.0), if what == "del" && resp.hovered() { RED } else { DIM });
                if resp.on_hover_text(tip).clicked() {
                    op = Some((i, what));
                }
            }
        }
    }
    if let Some((i, what)) = op {
        let mut save = true;
        match what {
            "cycle" => {
                let s = &mut app.active_mut().todos[i].status;
                *s = match *s {
                    TodoStatus::Pending => TodoStatus::InProgress,
                    TodoStatus::InProgress => TodoStatus::Done,
                    TodoStatus::Done => TodoStatus::Pending,
                };
            }
            "up" if i > 0 => app.active_mut().todos.swap(i, i - 1),
            "down" if i + 1 < n => app.active_mut().todos.swap(i, i + 1),
            "del" => {
                app.active_mut().todos.remove(i);
            }
            "edit" => {
                app.ui.plan_edit = Some((i, todos[i].text.clone()));
                save = false;
            }
            "save" => {
                if let Some((_, text)) = app.ui.plan_edit.take() {
                    let text = text.trim().to_string();
                    if text.is_empty() {
                        app.active_mut().todos.remove(i);
                    } else {
                        app.active_mut().todos[i].text = text;
                    }
                }
            }
            _ => save = false,
        }
        if save {
            app.save_active();
        }
    }
    if locked {
        ui.add_space(8.0);
        ui.label(faint(l!("The agent is working and updates the plan itself. Editing is available after it stops.", "Агент працює і сам оновлює план. Редагування — після зупинки.")));
        return;
    }
    // додати крок: поле й кнопка «+» в одній рамці, вирівняні по центру
    ui.add_space(6.0);
    let id = egui::Id::new("plan_input");
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let mut add = false;
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, if focused { Color32::from_rgb(0x4a, 0x4f, 0x5c) } else { LINE }))
        .rounding(10.0)
        .inner_margin(Margin { left: 10.0, right: 4.0, top: 3.0, bottom: 3.0 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_height(26.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut app.ui.plan_input)
                        .id(id)
                        .frame(false)
                        .vertical_align(Align::Center)
                        .hint_text(RichText::new(l!("Add a step…", "Додати крок…")).color(FAINT))
                        .desired_width(ui.available_width() - 26.0 - ui.spacing().item_spacing.x),
                );
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    add = true;
                    r.request_focus();
                }
                let ready = !app.ui.plan_input.trim().is_empty();
                let (br, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                let p = ui.painter();
                if ready {
                    let fill = if resp.hovered() { Color32::from_rgb(0x3e, 0x47, 0x5d) } else { Color32::from_rgb(0x30, 0x37, 0x48) };
                    p.rect(br, 7.0, fill, Stroke::new(1.0, ACC_STROKE));
                } else if resp.hovered() {
                    p.rect_filled(br, 7.0, HOVER);
                }
                let c = br.center();
                let col = if ready { Color32::WHITE } else { FAINT };
                p.line_segment([egui::pos2(c.x - 5.0, c.y), egui::pos2(c.x + 5.0, c.y)], Stroke::new(1.8, col));
                p.line_segment([egui::pos2(c.x, c.y - 5.0), egui::pos2(c.x, c.y + 5.0)], Stroke::new(1.8, col));
                if resp.on_hover_text(l!("Add step (Enter)", "Додати крок (Enter)")).clicked() {
                    add = true;
                }
            });
        });
    if add && !app.ui.plan_input.trim().is_empty() {
        let t = std::mem::take(&mut app.ui.plan_input).trim().to_string();
        app.add_plan_item(t);
    }
    // виконання — без обов'язкового «Автономно»
    if n > 0 && done < n && !app.is_running() {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if primary(ui, l!("▶ Run plan", "▶ Виконати план")).on_hover_text(l!("The agent will go through all unfinished steps itself and check the result", "Агент пройде всі невиконані кроки сам і перевірить результат")).clicked() {
                let ctx = ui.ctx().clone();
                app.execute_plan(&ctx);
            }
            if ghost(ui, RichText::new("⚙").color(DIM), l!("Round limit, time mode", "Ліміт раундів, режим по часу")).clicked() {
                app.ui.complex = true;
            }
        });
        ui.add_space(4.0);
        ui.label(faint(l!("Or just write in the chat — the agent sees the plan and marks steps.", "Або просто пиши в чат — агент бачить план і відмічає кроки.")));
    }
}

fn events_tab(app: &mut DamaskApp, ui: &mut egui::Ui) {
    if app.events.is_empty() {
        ui.label(dim(l!("Tool calls, plan changes, context compaction and errors will show up here.", "Тут з'являться виклики тулів, зміни плану, стиснення контексту й помилки.")));
        return;
    }
    ui.horizontal(|ui| {
        ui.label(faint(lf!("events: {}", "{} подій", app.events.len())));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon(ui, l!("clear", "очистити"), l!("Clear log", "Очистити журнал")).clicked() {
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

fn project_tab(app: &mut DamaskApp, ui: &mut egui::Ui) {
    let cwd = app.project.cwd.clone();
    ui.label(faint(l!("PROJECT FOLDER", "ПАПКА ПРОЄКТУ")));
    ui.add(egui::Label::new(RichText::new(cwd.display().to_string()).monospace().size(12.0).color(TX)).wrap());
    ui.horizontal(|ui| {
        if chip(ui, l!("📁 Change…", "📁 Змінити…"), false).clicked() {
            app.pick_folder();
        }
        if chip(ui, l!("↗ Open", "↗ Відкрити"), false).clicked() {
            super::open_path(&cwd);
        }
        if icon(ui, "⟳", l!("Rescan", "Пересканувати")).clicked() {
            app.rescan_project();
        }
    });
    ui.add_space(12.0);
    ui.label(faint(l!("PROJECT INSTRUCTIONS", "ІНСТРУКЦІЇ ПРОЄКТУ")));
    match app.project.agents.clone() {
        Some((path, _, full)) => {
            ui.label(dim(lf!("{} · {} chars (≤ {} go to the prompt)", "{} · {} симв. (у промпт ≤ {})", path.file_name().unwrap_or_default().to_string_lossy(), full, crate::project::AGENTS_CAP)));
            if chip(ui, l!("✏ Open", "✏ Відкрити"), false).clicked() {
                super::open_path(&path);
            }
        }
        None => {
            ui.label(dim(l!("AGENTS.md not found. Describe the stack, build/test commands and rules in it — the agent will read it every turn.", "AGENTS.md не знайдено. Опиши в ньому стек, команди збірки/тестів і правила — агент читатиме його щоходу.")));
            if chip(ui, l!("+ Create AGENTS.md", "+ Створити AGENTS.md"), false).clicked() {
                let p = cwd.join("AGENTS.md");
                match std::fs::write(&p, crate::project::agents_template()) {
                    Ok(_) => {
                        app.rescan_project();
                        super::open_path(&p);
                    }
                    Err(e) => app.toast(lf!("Could not create: {e}", "Не вдалося створити: {e}")),
                }
            }
        }
    }
    ui.add_space(12.0);
    ui.label(faint(l!("SKILLS", "СКАЙЛИ")));
    ui.label(dim(l!("Only the name and description go into the prompt; the agent reads the full SKILL.md itself when needed.", "У промпт іде лише назва й опис; повний SKILL.md агент читає сам, коли потрібно.")));
    if app.project.skills.is_empty() {
        ui.label(faint(l!("None. Put <name>/SKILL.md into the project's .mk/skills/ or the global folder.", "Немає. Поклади <назва>/SKILL.md у .mk/skills/ проєкту або в глобальну папку.")));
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
        .on_hover_text(l!("Click to open SKILL.md", "Клік — відкрити SKILL.md"))
        .clicked()
        .then(|| super::open_path(&s.path));
    }
    ui.horizontal(|ui| {
        if chip(ui, "📂 .mk/skills", false).clicked() {
            let d = cwd.join(".mk").join("skills");
            let _ = std::fs::create_dir_all(&d);
            super::open_path(&d);
        }
        if chip(ui, l!("🌍 global", "🌍 глобальні"), false).clicked() {
            let d = crate::project::global_skills_dir();
            let _ = std::fs::create_dir_all(&d);
            super::open_path(&d);
        }
    });
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.label(faint(l!("GIT CHANGES", "ЗМІНИ GIT")));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon(ui, "⟳", l!("Refresh git status", "Оновити git status")).clicked() {
                app.refresh_git();
            }
        });
    });
    match app.git.clone() {
        Some(git) => {
            let branch = if git.branch.is_empty() { "HEAD" } else { git.branch.as_str() };
            let n_files = git.files.len();
            ui.horizontal_wrapped(|ui| {
                egui::Frame::none()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE))
                    .rounding(8.0)
                    .inner_margin(Margin::symmetric(8.0, 3.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(format!("🌿 {branch}")).monospace().size(11.5).color(GREEN));
                    });
                ui.label(faint(if n_files == 0 {
                    l!("clean", "чисто").to_string()
                } else {
                    lf!("{n_files} changed", "змінено: {n_files}")
                }));
            });
            if !git.files.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if chip(ui, l!("👁 Full Diff", "👁 Повний diff"), false).clicked() {
                        app.open_diff(None);
                    }
                    if !app.is_running()
                        && chip(ui, l!("🔍 Review Diff", "🔍 Рев'ю diff"), false)
                            .on_hover_text(l!("Ask the agent to review uncommitted git changes", "Попросити агента перевірити незакомічені зміни git"))
                            .clicked()
                    {
                        let ctx = ui.ctx().clone();
                        app.send_text(
                            "Review the current uncommitted git diff and flag any bugs, edge cases, or improvements.".into(),
                            vec![],
                            &ctx,
                        );
                    }
                });
                ui.add_space(4.0);
                let mut open_file: Option<String> = None;
                for f in git.files.iter().take(25) {
                    let badge_col = match f.status.as_str() {
                        "M" | "MM" | "AM" => YELLOW,
                        "A" | "??" => GREEN,
                        "D" => RED,
                        _ => BLUE,
                    };
                    let r = egui::Frame::none()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE_SOFT))
                        .rounding(7.0)
                        .inner_margin(Margin::symmetric(8.0, 4.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("{:<2}", f.status)).monospace().size(11.0).color(badge_col));
                                ui.label(RichText::new(short(&f.path, 34)).monospace().size(11.5).color(TX));
                            });
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_text(lf!("{}\nclick — inspect diff", "{}\nклік — переглянути diff", f.path));
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r.clicked() {
                        open_file = Some(f.path.clone());
                    }
                    ui.add_space(2.0);
                }
                if n_files > 25 {
                    ui.label(faint(lf!("… and {} more", "… і ще {}", n_files - 25)));
                }
                if let Some(p) = open_file {
                    app.open_diff(Some(p));
                }
            } else {
                ui.label(faint(l!("Working tree clean.", "Робоче дерево чисте.")));
            }
        }
        None => {
            ui.label(faint(l!("Not a git repository.", "Не є git-репозиторієм.")));
        }
    }
}

/// Дописати перетягнутий шлях у поле вводу через пробіл (не зліплюючи з текстом і попереднім шляхом).
fn append_path(input: &mut String, path: &str) {
    if !input.is_empty() && !input.ends_with(char::is_whitespace) {
        input.push(' ');
    }
    input.push_str(path);
}

pub fn short(s: &str, n: usize) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() <= n {
        s
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_paths_are_separated() {
        let mut s = String::new();
        append_path(&mut s, "C:\\a.txt");
        assert_eq!(s, "C:\\a.txt");
        append_path(&mut s, "C:\\b.rs");
        assert_eq!(s, "C:\\a.txt C:\\b.rs");
        let mut s = String::from("look at\n");
        append_path(&mut s, "C:\\c.md");
        assert_eq!(s, "look at\nC:\\c.md");
    }

    #[test]
    fn top_bar_buttons_have_symmetric_vertical_margins() {
        assert_eq!(TOP_BAR_H, 48.0);
        assert_eq!(BTN_H, 30.0);
        assert_eq!((TOP_BAR_H - BTN_H) / 2.0, 9.0);
    }
}
