//! Стрічка чату.
use super::markdown;
use super::panels::short;
use super::theme::*;
use super::{Action, Conn, DamaskApp};
use crate::openai::Message;
use eframe::egui::{self, text::LayoutJob, Align, Color32, FontId, Layout, Margin, RichText, Stroke, TextFormat, Vec2};
use std::collections::HashMap;

pub fn is_error_output(out: &str) -> bool {
    let t = out.trim_start();
    t.starts_with("ERROR") || t.starts_with("DENIED") || t.starts_with("REPEAT") || out.contains("[TIMEOUT") || out.contains("\n[exit ")
}

fn tool_icon(name: &str) -> &'static str {
    match name {
        "bash" => "⌨",
        "read" => "📄",
        "write" => "✏",
        "edit" | "multi_edit" => "✎",
        "ls" => "📁",
        "grep" => "🔍",
        "glob" | "subagent" => "🔎",
        "todo" => "📋",
        "fetch" | "web_search" => "🌐",
        "screenshot" => "📷",
        "show_image" => "🖼",
        _ => "🔌",
    }
}

fn suggest() -> [(&'static str, &'static str); 4] {
    [
        ("⚗", l!("Run the tests and fix the failing ones", "Запусти тести і виправ ті, що падають")),
        ("🔍", l!("Review the last commit and fix what you find", "Зроби код-ревʼю останнього коміту і виправ знайдене")),
        ("📄", l!("Study the project and write a README with run commands", "Вивчи проєкт і напиши README з командами запуску")),
        ("🗺", l!("Describe the project architecture and create AGENTS.md", "Опиши архітектуру проєкту і створи AGENTS.md")),
    ]
}

fn message_matches_query(m: &Message, q_lower: &str, results: &HashMap<&str, &Message>, show_thinking: bool) -> bool {
    match m.role.as_str() {
        "user" if m.auto => false,
        "user" => visible_user_text(&m.content.as_text()).to_lowercase().contains(q_lower),
        "assistant" => {
            if strip_done(&m.content.as_text()).to_lowercase().contains(q_lower) {
                return true;
            }
            if show_thinking && m.reasoning.as_ref().is_some_and(|r| r.to_lowercase().contains(q_lower)) {
                return true;
            }
            m.tool_calls.as_ref().is_some_and(|calls| {
                calls.iter().any(|c| {
                    c.function.name.to_lowercase().contains(q_lower)
                        || c.function.arguments.to_lowercase().contains(q_lower)
                        || results.get(c.id.as_str()).is_some_and(|r| r.content.as_text().to_lowercase().contains(q_lower))
                })
            })
        }
        _ => false,
    }
}

fn count_search_matches(h: &[Message], q_lower: &str, show_thinking: bool) -> usize {
    let results: HashMap<&str, &Message> = h.iter().filter(|m| m.role == "tool").filter_map(|m| m.tool_call_id.as_deref().map(|id| (id, m))).collect();
    h.iter().filter(|m| message_matches_query(m, q_lower, &results, show_thinking)).count()
}

pub fn show(app: &mut DamaskApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let visible: usize = app.active().history.iter().filter(|m| m.role != "system").count();
    if visible == 0 && !app.running_here() && !app.ui.chat_search {
        // вузьке вікно: по боках робочої області лишається відступ 20 px
        let r = ui.available_rect_before_wrap().shrink2(Vec2::new(20.0, 0.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r), |ui| empty_state(app, ui, actions));
        return;
    }
    if app.ui.chat_search {
        let q = app.ui.chat_search_q.trim().to_lowercase();
        let match_count = if q.is_empty() { 0 } else { count_search_matches(&app.active().history, &q, app.cfg.ui.show_thinking) };
        let w = (ui.available_width() - 44.0).clamp(200.0, 780.0);
        let pad = ((ui.available_width() - w) / 2.0).max(22.0);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            egui::Frame::none()
                .fill(CARD)
                .stroke(Stroke::new(1.0, LINE))
                .rounding(10.0)
                .inner_margin(Margin::symmetric(10.0, 5.0))
                .show(ui, |ui| {
                    ui.set_width((w - 20.0).max(160.0));
                    ui.horizontal(|ui| {
                        ui.label(faint("🔍"));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut app.ui.chat_search_q)
                                .hint_text(l!("Search messages in this chat…", "Пошук повідомлень у цьому чаті…"))
                                .desired_width((ui.available_width() - 190.0).max(110.0)),
                        );
                        if app.ui.chat_search_focus {
                            r.request_focus();
                            app.ui.chat_search_focus = false;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon(ui, "✕", l!("Close search (Esc)", "Закрити пошук (Esc)")).clicked() {
                                app.ui.chat_search = false;
                                app.ui.chat_search_q.clear();
                            }
                            if !q.is_empty() {
                                let label = if match_count == 0 {
                                    l!("0 matches", "0 збігів").to_string()
                                } else {
                                    lf!("showing {match_count} match(es)", "показано збігів: {match_count}")
                                };
                                ui.label(RichText::new(label).size(11.5).color(if match_count > 0 { BLUE } else { FAINT }));
                            }
                        });
                    });
                });
        });
        ui.add_space(2.0);
    }
    egui::ScrollArea::vertical().id_salt(("chat", app.active().id)).stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
        let w = (ui.available_width() - 44.0).clamp(200.0, 780.0);
        let pad = ((ui.available_width() - w) / 2.0).max(22.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(w);
                ui.add_space(18.0);
                messages(app, ui, actions);
                live(app, ui);
                queued(app, ui, actions);
                error_card(app, ui, actions);
                ui.add_space(14.0);
            });
        });
    });
}

fn empty_state(app: &mut DamaskApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let w = ui.available_width().min(560.0);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.16).max(20.0));
        if std::env::var_os("MK_MOODS").is_some() {
            // тестовий хук: усі вирази маскота в ряд (для скріншотів)
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 8.0 * 66.0).max(0.0) / 2.0);
                for m in [Mood::Idle, Mood::Happy, Mood::Thinking, Mood::Reading, Mood::Writing, Mood::Running, Mood::Asking, Mood::Error] {
                    ui.vertical(|ui| {
                        ui.set_width(58.0);
                        mascot(ui, 56.0, m, "");
                        ui.label(faint(m.label()));
                    });
                }
            });
            ui.add_space(10.0);
        }
        mascot(ui, 88.0, app.mood(), l!("Hi, I'm Damask — the anvil your code is forged on", "Привіт! Я Damask — ковадло, на якому кується твій код"));
        ui.add_space(14.0);
        ui.label(RichText::new(l!("What shall we work on?", "Чим займемось?")).size(26.0).color(TX).family(bold_family()));
        ui.add_space(4.0);
        let folder = app.project.cwd.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| app.project.cwd.display().to_string());
        let r = ui.add(egui::Label::new(dim(format!("📁 {folder}"))).sense(egui::Sense::click()));
        if r.on_hover_text(lf!("{}\nclick to choose another project folder", "{}\nклік — вибрати іншу папку проєкту", app.project.cwd.display())).clicked() {
            actions.push(Action::PickFolder);
        }
        ui.add_space(20.0);
        // нема з'єднання — один великий заклик, без технічних деталей
        if !matches!(app.conn, Conn::Online) {
            egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(14.0).inner_margin(Margin::symmetric(18.0, 14.0)).show(ui, |ui| {
                ui.set_width(w - 36.0);
                ui.vertical_centered(|ui| {
                    if app.scanning || matches!(app.conn, Conn::Checking) {
                        ui.horizontal(|ui| {
                            spinner(ui);
                            ui.label(dim(l!("Looking for a local AI (Damask Engine, PolyStrata, Ollama, LM Studio…)", "Шукаю локальний ШІ (Damask Engine, PolyStrata, Ollama, LM Studio…)")));
                        });
                    } else {
                        ui.label(bold(l!("No AI connected", "ШІ не підключено"), 14.0));
                        ui.label(faint(l!("Start a local model or find a server that is already running.", "Запусти локальну модель або знайди сервер, що вже працює.")));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if primary(ui, l!("🔍 Find and connect", "🔍 Знайти й підключити")).clicked() {
                                app.discover(true);
                            }
                            if chip(ui, l!("⬇ Download model", "⬇ Завантажити модель"), false).on_hover_text(l!("Damask Engine and Qwen4 for 12 GB VRAM", "Damask Engine і Qwen4 для 12 ГБ VRAM")).clicked() {
                                super::model_manager::open(app);
                            }
                            if chip(ui, l!("▶ Start model…", "▶ Запустити модель…"), false).clicked() {
                                app.cfg.show_right = true;
                                app.ui.tab = super::Tab::System;
                            }
                        });
                    }
                });
            });
            ui.add_space(14.0);
        }
        for (ic, text) in suggest().iter() {
            let r = ui.add(
                egui::Button::new(RichText::new(format!("{ic}   {text}")).color(DIM).size(13.0))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, LINE_SOFT))
                    .rounding(10.0)
                    .min_size(Vec2::new(w, 36.0)),
            );
            if r.clicked() {
                actions.push(Action::SetInput(text.to_string()));
            }
            ui.add_space(2.0);
        }
        if app.project.agents.is_none() {
            ui.add_space(10.0);
            ui.label(faint(l!("Tip: AGENTS.md in the project folder gives the agent build commands and rules.", "Порада: AGENTS.md у папці проєкту дає агенту команди збірки й правила.")));
        }
    });
}

fn messages(app: &DamaskApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let s = app.active();
    let h = &s.history;
    let results: HashMap<&str, &Message> = h.iter().filter(|m| m.role == "tool").filter_map(|m| m.tool_call_id.as_deref().map(|id| (id, m))).collect();
    let search_q = if app.ui.chat_search { app.ui.chat_search_q.trim().to_lowercase() } else { String::new() };
    let filtering = !search_q.is_empty();
    let start = if filtering { 0 } else { h.len().saturating_sub(app.ui.show_n) };
    if start > 0 {
        ui.vertical_centered(|ui| {
            if chip(ui, lf!("↑ show earlier ({start})", "↑ показати раніші ({start})"), false).clicked() {
                actions.push(Action::ShowMore);
            }
        });
        ui.add_space(8.0);
    }
    let last_assistant = h.iter().rposition(|m| m.role == "assistant" && !m.content.as_text().is_empty());
    let busy = app.is_running();
    // ходи з контрольними точками (для кнопки «Відкотити»)
    let cps: Vec<(usize, u64)> = h.iter().enumerate().filter(|(_, m)| m.role == "user" && m.cp > 0).map(|(i, m)| (i, m.cp)).collect();
    let mut prev_todo = false; // кілька «план оновлено» поспіль показуємо одним рядком
    let mut shown_matches = 0usize;
    for (i, m) in h.iter().enumerate().skip(start) {
        if filtering && !message_matches_query(m, &search_q, &results, app.cfg.ui.show_thinking) {
            continue;
        }
        if m.role != "tool" && m.role != "assistant" {
            prev_todo = false;
        }
        let mut render_msg = |ui: &mut egui::Ui, prev_todo: &mut bool| match m.role.as_str() {
            "user" if m.auto => {
                let t = m.content.as_text();
                if t != "[image from read]" && !t.starts_with("[image from ") {
                    divider(ui, stage_label(&t), FAINT, &short(&t, 600));
                }
            }
            "user" if is_plan_execution(&m.content.as_text()) => {
                divider(ui, l!("▶  Running the plan", "▶  Виконання за планом"), BLUE, visible_user_text(&m.content.as_text()));
            }
            "user" => user_bubble(app, ui, m, i, busy, (s.id, &cps), actions),
            "assistant" => {
                if let Some(r) = m.reasoning.as_ref().filter(|_| app.cfg.ui.show_thinking) {
                    thinking(ui, r, m.ms, ("think", s.id, i));
                }
                let text = strip_done(&m.content.as_text());
                if !text.is_empty() {
                    assistant_card(app, ui, &text, i as u64 + s.id as u64 * 100_000, Some(i) == last_assistant && !busy, (m.pp, m.tg), actions);
                }
                if !text.is_empty() {
                    *prev_todo = false;
                }
                if let Some(calls) = &m.tool_calls {
                    let todo_only = !calls.is_empty() && calls.iter().all(|c| c.function.name == "todo");
                    if !(todo_only && *prev_todo) {
                        tool_group(app, ui, calls, &results, (s.id, i));
                    }
                    *prev_todo = todo_only;
                }
            }
            _ => {}
        };
        if filtering {
            shown_matches += 1;
            egui::Frame::none()
                .stroke(Stroke::new(1.0, ACC.linear_multiply(0.45)))
                .rounding(12.0)
                .inner_margin(Margin::same(8.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(l!("🔍 match", "🔍 збіг")).size(11.0).color(ACC));
                    render_msg(ui, &mut prev_todo);
                });
            ui.add_space(6.0);
        } else {
            render_msg(ui, &mut prev_todo);
        }
    }
    if filtering && shown_matches == 0 {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(dim(l!("No messages match your search.", "Немає повідомлень за цим запитом.")));
        });
    }
}

/// Хід «Виконати за планом»: задачу вже показано в бульбашці планування — не дублюємо.
pub fn is_plan_execution(t: &str) -> bool {
    t.contains("\n\n[Autonomous mode] Execute the existing todo plan")
}

/// Тонкий роздільник з підписом посередині (етапи автономної роботи).
fn divider(ui: &mut egui::Ui, label: &str, color: egui::Color32, tip: &str) {
    ui.add_space(4.0);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 20.0), egui::Sense::hover());
    let galley = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(11.5), color);
    let c = rect.center();
    let half = galley.size().x / 2.0 + 10.0;
    let st = Stroke::new(1.0, LINE_SOFT);
    if c.x - half > rect.left() + 20.0 {
        ui.painter().line_segment([egui::pos2(rect.left() + 20.0, c.y), egui::pos2(c.x - half, c.y)], st);
        ui.painter().line_segment([egui::pos2(c.x + half, c.y), egui::pos2(rect.right() - 20.0, c.y)], st);
    }
    ui.painter().galley(c - galley.size() / 2.0, galley, color);
    if !tip.is_empty() {
        resp.on_hover_text(tip);
    }
    ui.add_space(10.0);
}

/// Коротка мітка етапу автономної роботи замість службового англійського промпту.
pub fn stage_label(t: &str) -> &'static str {
    if t.starts_with("All plan items are done") {
        l!("Checking the result", "Перевірка результату")
    } else if t.contains("min remain") {
        l!("Improving until time runs out", "Покращення до кінця часу")
    } else if t.starts_with("Continue") {
        l!("Continuing the plan", "Продовження плану")
    } else if t.contains("context") || t.contains("Summary") {
        l!("Context compacted", "Контекст стиснуто")
    } else {
        l!("Autonomous step", "Автономний крок")
    }
}

/// Прибрати технічний маркер DONE з кінця відповіді.
pub fn strip_done(t: &str) -> String {
    let trimmed = t.trim_end();
    match trimmed.rsplit_once('\n') {
        Some((head, last)) if last.trim().trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("done") => head.trim_end().to_string(),
        None if trimmed.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("done") => l!("✓ Done", "✓ Готово").to_string(),
        _ => t.to_string(),
    }
}

/// Текст запиту без службових інструкцій харнесу ([Planning mode], [Autonomous mode]).
pub fn visible_user_text(t: &str) -> &str {
    let cut = ["\n\n[Planning mode]", "\n\n[Autonomous mode]", crate::project::ATTACHED_MARK, crate::project::COMMAND_MARK, crate::agent::PLAN_MARK].iter().filter_map(|m| t.find(m)).min();
    match cut {
        Some(i) => &t[..i],
        None => t,
    }
}

fn user_bubble(app: &DamaskApp, ui: &mut egui::Ui, m: &Message, i: usize, busy: bool, cps: (u32, &[(usize, u64)]), actions: &mut Vec<Action>) {
    let raw = m.content.as_text();
    let mode = if raw.contains("\n\n[Planning mode]") {
        Some(l!("📋 planning", "📋 планування"))
    } else if raw.contains("\n\n[Autonomous mode]") {
        Some(l!("⟳ autonomous run", "⟳ автономне виконання"))
    } else {
        None
    };
    let text = visible_user_text(&raw).to_string();
    let image_urls: Vec<&str> = match &m.content {
        crate::openai::Content::Parts(ps) => ps
            .iter()
            .filter_map(|p| match p {
                crate::openai::Part::ImageUrl { image_url } => Some(image_url.url.as_str()),
                _ => None,
            })
            .collect(),
        crate::openai::Content::Text(_) => Vec::new(),
    };
    let top = ui.cursor().top();
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let max = ui.available_width() * 0.8;
        let r = egui::Frame::none()
            .fill(CARD2)
            .rounding(16.0)
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_max_width(max);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    if !text.is_empty() || image_urls.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&text).size(14.0).color(TX)).wrap());
                    }
                    if let Some(mode) = mode {
                        ui.label(RichText::new(mode).size(11.0).color(BLUE));
                    }
                    if !image_urls.is_empty() {
                        if !text.is_empty() {
                            ui.add_space(4.0);
                        }
                        let mut failed_imgs = 0usize;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for (idx, url) in image_urls.iter().enumerate() {
                                use std::hash::{Hash, Hasher};
                                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                                url.hash(&mut hasher);
                                let key = format!("user_img:{:x}", hasher.finish());
                                if let Some((tex, [w, h])) = app.get_data_url_tex(ui.ctx(), &key, url) {
                                    if w > 0 && h > 0 {
                                        let max_w = 260.0f32.min((max - 28.0).max(48.0));
                                        let max_h = 180.0f32;
                                        let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
                                        let sz = Vec2::new((w as f32 * scale).max(24.0), (h as f32 * scale).max(24.0));
                                        let frame_resp = egui::Frame::none()
                                            .fill(CODE_BG)
                                            .stroke(Stroke::new(1.0, LINE))
                                            .rounding(8.0)
                                            .inner_margin(Margin::same(2.0))
                                            .show(ui, |ui| {
                                                ui.add(egui::Image::new((tex.id(), sz)).rounding(6.0).sense(egui::Sense::click()))
                                            });
                                        let resp = frame_resp.inner.on_hover_text(lf!("{w}×{h} · click to open", "{w}×{h} · клік — відкрити"));
                                        if resp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if resp.clicked() {
                                            let dir = std::env::temp_dir().join("damask-preview");
                                            if let Some(p) = super::data_url_to_file(url, &dir, idx) {
                                                super::open_path(std::path::Path::new(&p));
                                            } else if std::path::Path::new(url).exists() {
                                                super::open_path(std::path::Path::new(url));
                                            }
                                        }
                                        continue;
                                    }
                                }
                                failed_imgs += 1;
                            }
                        });
                        if failed_imgs > 0 {
                            ui.label(faint(lf!("🖼 images: {failed_imgs}", "🖼 {failed_imgs} зображ.")));
                        }
                    }
                });
            })
            .response;
        let _ = r;
    });
    // дії — тихий рядок під бульбашкою праворуч; висота зарезервована, щоб нічого не стрибало
    let row = action_row(ui);
    let hovered = ui.rect_contains_pointer(egui::Rect::from_min_max(egui::pos2(row.left(), top), row.max));
    {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)));
        let ui = &mut ui;
        ui.spacing_mut().item_spacing.x = 2.0;
        if hovered {
            if mini_icon(ui, "⧉", l!("Copy", "Копіювати")).clicked() {
                actions.push(Action::Copy(text.clone()));
            }
            if !busy {
                if mini_icon(ui, "✎", l!("Edit: put the text back into the input and remove everything after it (files the agent changed after it are restored)", "Редагувати: повернути текст у поле вводу і прибрати все після нього (файли, змінені агентом після нього, повертаються)")).clicked() {
                    actions.push(Action::EditFrom(i));
                }
                // файл-маніфест є лише там, де агент щось змінював
                let (sid, list) = cps;
                let changed = list.iter().filter(|(j, _)| *j >= i).any(|(_, cp)| crate::checkpoint::turn_dir(sid, *cp).join("manifest.json").exists());
                if changed && mini_icon(ui, "↶", l!("Rewind: restore files and the conversation to the state before this message", "Відкотити: повернути файли й розмову до стану перед цим повідомленням")).clicked() {
                    actions.push(Action::Rewind(i));
                }
            }
        }
    }
    ui.add_space(4.0);
}

/// Рядок дій фіксованої висоти: іконки малюються поверх нього, тож наведення не змінює розмітку.
fn action_row(ui: &mut egui::Ui) -> egui::Rect {
    ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), egui::Sense::hover()).0
}

/// Маленька іконка-дія (24×24) для рядків під повідомленнями.
fn mini_icon(ui: &mut egui::Ui, ic: &str, tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, ic, egui::FontId::proportional(13.0), if resp.hovered() { TX } else { FAINT });
    resp.on_hover_text(tip)
}

/// Запити в черзі: видно в чаті як надіслані, підуть разом одним повідомленням після поточної задачі.
fn queued(app: &DamaskApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let sid = app.active().id;
    let mine: Vec<(usize, &String)> = app.queue.iter().enumerate().filter(|(_, q)| q.0 == sid).map(|(k, q)| (k, &q.1)).collect();
    if mine.is_empty() {
        return;
    }
    ui.add_space(10.0);
    for (k, text) in &mine {
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            let max = ui.available_width() * 0.8;
            let r = egui::Frame::none()
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0, LINE))
                .rounding(16.0)
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_max_width(max);
                    ui.add(egui::Label::new(RichText::new(visible_user_text(text)).size(14.0).color(DIM)).wrap());
                })
                .response;
            if ui.rect_contains_pointer(r.rect.expand(30.0)) {
                // поверх, ліворуч від бульбашки — не зсуває рядок
                let br = egui::Rect::from_min_size(egui::pos2(r.rect.left() - 28.0, r.rect.top() + 4.0), Vec2::splat(24.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br));
                if mini_icon(&mut child, "✕", l!("Remove from queue", "Прибрати з черги")).clicked() {
                    actions.push(Action::Unqueue(*k));
                }
            }
        });
        ui.add_space(6.0);
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let n = mine.len();
        let label = if n == 1 { l!("⏳ queued — will be sent when the agent finishes", "⏳ у черзі — піде, щойно агент завершить").to_string() } else { lf!("⏳ {n} queued — will be sent together as one message", "⏳ у черзі {n} — підуть разом одним повідомленням") };
        ui.label(RichText::new(label).size(11.5).color(FAINT));
    });
    ui.add_space(8.0);
}

/// Витягти всі `[MEDIA:<шлях>]` з тексту, повернувши очищений текст і список шляхів.
pub fn extract_media(text: &str) -> (String, Vec<String>) {
    let mut paths = Vec::new();
    let mut kept_lines = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        let mut cleaned = String::new();
        let mut found_in_line = false;
        while let Some(start) = rest.find("[MEDIA:") {
            cleaned.push_str(&rest[..start]);
            let after = &rest[start + 7..];
            if let Some(end) = after.find(']') {
                let p = after[..end].trim();
                if !p.is_empty() {
                    paths.push(p.to_string());
                }
                rest = &after[end + 1..];
                found_in_line = true;
            } else {
                cleaned.push_str(&rest[start..]);
                rest = "";
                break;
            }
        }
        cleaned.push_str(rest);
        if found_in_line && cleaned.trim().is_empty() {
            continue;
        }
        kept_lines.push(if found_in_line { cleaned } else { line.to_string() });
    }
    let clean_text = kept_lines.join("\n").trim_end().to_string();
    (clean_text, paths)
}

fn open_media_viewer(path: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd").args(["/C", "start", "", path]).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn render_media_images(app: &DamaskApp, ui: &mut egui::Ui, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    let max_w = ui.available_width().min(460.0).max(60.0);
    let max_h = 340.0f32;
    for path in paths {
        if let Some((tex, [w, h])) = app.get_image_tex(ui.ctx(), path) {
            if w == 0 || h == 0 {
                continue;
            }
            let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
            let sz = Vec2::new((w as f32 * scale).max(24.0), (h as f32 * scale).max(24.0));
            ui.add_space(4.0);
            let frame_resp = egui::Frame::none()
                .fill(CODE_BG)
                .stroke(Stroke::new(1.0, LINE))
                .rounding(10.0)
                .inner_margin(Margin::same(2.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Image::new((tex.id(), sz))
                            .rounding(8.0)
                            .sense(egui::Sense::click()),
                    )
                });
            let resp = frame_resp.inner.on_hover_text(lf!(
                "{path}\n{w}×{h} · click to open",
                "{path}\n{w}×{h} · клік — відкрити"
            ));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                open_media_viewer(path);
            }
        }
    }
}

fn assistant_card(app: &DamaskApp, ui: &mut egui::Ui, text: &str, salt: u64, last: bool, speed: (f32, f32), actions: &mut Vec<Action>) {
    let (clean_text, media) = extract_media(text);
    let r = ui.vertical(|ui| {
        ui.set_min_width(ui.available_width());
        ui.set_max_width(ui.available_width());
        if !clean_text.is_empty() {
            markdown::render(ui, &clean_text, salt);
        }
        render_media_images(app, ui, &media);
    });
    let hovered = ui.rect_contains_pointer(r.response.rect.expand2(Vec2::new(0.0, 14.0)));
    // дії під відповіддю: видно на останній або при наведенні; місце резервується, щоб нічого не стрибало
    let row = action_row(ui);
    {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)));
        let ui = &mut ui;
        ui.spacing_mut().item_spacing.x = 2.0;
        if hovered || last {
            if mini_icon(ui, "⧉", l!("Copy answer", "Копіювати відповідь")).clicked() {
                actions.push(Action::Copy(clean_text.clone()));
            }
            if last && mini_icon(ui, "↻", l!("Regenerate answer", "Згенерувати відповідь заново")).clicked() {
                actions.push(Action::Retry);
            }
        }
        // швидкість моделі: генерація (decode) і обробка промпту (prefill)
        let (pp, tg) = speed;
        // MK_NOSPEED: тестовий хук для запису відео без цифр швидкості
        if app.cfg.ui.show_speed && (tg > 0.0 || pp > 0.0) && std::env::var_os("MK_NOSPEED").is_none() {
            ui.add_space(8.0);
            let mut parts = Vec::new();
            if tg > 0.0 {
                parts.push(lf!("decode {tg:.1} tok/s", "decode {tg:.1} т/с"));
            }
            if pp > 0.0 {
                parts.push(lf!("prefill {pp:.0} tok/s", "prefill {pp:.0} т/с"));
            }
            ui.label(RichText::new(parts.join(" · ")).size(11.0).color(FAINT))
                .on_hover_text(l!("decode — answer generation speed\nprefill — prompt (context) reading speed", "decode — швидкість генерації відповіді\nprefill — швидкість читання промпту (контексту)"));
        }
    }
    ui.add_space(6.0);
}

fn thinking(ui: &mut egui::Ui, text: &str, ms: u64, salt: impl std::hash::Hash) {
    ui.horizontal(|ui| {
        let label = if ms > 0 { lf!("✦ Thought · {:.1}s", "✦ Думало · {:.1}с", ms as f32 / 1000.0) } else { l!("✦ Thought", "✦ Думало").into() };
        egui::CollapsingHeader::new(RichText::new(label).color(FAINT).size(12.0)).id_salt(salt).default_open(false).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).italics().size(12.0).color(DIM)).wrap());
        });
    });
}

fn tool_group(app: &DamaskApp, ui: &mut egui::Ui, calls: &[crate::openai::ToolCallMsg], results: &HashMap<&str, &Message>, salt: (u32, usize)) {
    let n = calls.len();
    let failed = calls.iter().filter(|c| results.get(c.id.as_str()).map(|r| is_error_output(&r.content.as_text())).unwrap_or(false)).count();
    let total_ms: u64 = calls.iter().filter_map(|c| results.get(c.id.as_str()).map(|r| r.ms)).sum();
    let names: Vec<&str> = calls.iter().map(|c| c.function.name.as_str()).collect();
    // оновлення плану видно на панелі «План» — тут лише тихий рядок
    if failed == 0 && names.iter().all(|n| *n == "todo") {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(l!("📋 plan updated", "📋 план оновлено")).size(12.0).color(FAINT)).on_hover_text(l!("Details are in the Plan panel", "Деталі — на панелі «План»"));
        });
        ui.add_space(6.0);
        return;
    }
    let mut head = if n == 1 {
        let c = &calls[0];
        format!("{} {}  {}", tool_icon(&c.function.name), c.function.name, short(&crate::tools::summarize_args(&c.function.name, &c.function.arguments), 60))
    } else {
        let mut uniq: Vec<&str> = Vec::new();
        for n in &names {
            if !uniq.contains(n) {
                uniq.push(n);
            }
        }
        format!("{} {}  ·  {n}", tool_icon(uniq[0]), short(&uniq.join(", "), 50))
    };
    if failed > 0 {
        head.push_str(&format!("  ·  {failed} ✗"));
    }
    if total_ms >= 100 {
        head.push_str(&lf!("  ·  {:.1}s", "  ·  {:.1}с", total_ms as f32 / 1000.0));
    }
    let single = n == 1;
    let mut group_media: Vec<String> = Vec::new();
    for c in calls {
        if let Some(res) = results.get(c.id.as_str()) {
            let (_, m) = extract_media(&res.content.as_text());
            group_media.extend(m);
        }
    }
    egui::CollapsingHeader::new(RichText::new(head).size(12.5).color(if failed > 0 { YELLOW } else { FAINT })).id_salt(("tools", salt)).default_open(false).show(ui, |ui| {
        for c in calls {
            let res = results.get(c.id.as_str());
            let raw_out = res.map(|r| r.content.as_text()).unwrap_or_default();
            let (out, _) = extract_media(&raw_out);
            if single {
                // один виклик: заголовок уже описує його — одразу вивід
                tool_output(ui, c, &out);
                continue;
            }
            let bad = is_error_output(&out);
            let status = match res {
                None => "…".to_string(),
                Some(r) => lf!("{} {:.1}s", "{} {:.1}с", if bad { "✗" } else { "✓" }, r.ms as f32 / 1000.0),
            };
            let line = format!("{} {}  {}   {status}", tool_icon(&c.function.name), c.function.name, short(&crate::tools::summarize_args(&c.function.name, &c.function.arguments), 70));
            egui::CollapsingHeader::new(RichText::new(line).monospace().size(12.0).color(if bad { RED } else { DIM })).id_salt(("tool", &c.id)).default_open(false).show(ui, |ui| {
                tool_output(ui, c, &out);
            });
        }
    });
    render_media_images(app, ui, &group_media);
    ui.add_space(6.0);
}

fn tool_fmt(color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::monospace(11.5),
        color,
        ..Default::default()
    }
}

fn split_line_prefix(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start_matches(' ');
    let lead = line.len() - trimmed.len();
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 7 && trimmed.as_bytes().get(digits) == Some(&b'|') {
        let split_at = lead + digits + 1;
        Some((&line[..split_at], &line[split_at..]))
    } else {
        None
    }
}

fn is_diff_like(name: &str, out: &str) -> bool {
    name == "edit"
        || out.starts_with("@@ ")
        || out.contains("\n@@ ")
        || out.starts_with("diff --git ")
        || out.contains("\ndiff --git ")
        || ((out.starts_with("--- ") || out.contains("\n--- ")) && (out.starts_with("+++ ") || out.contains("\n+++ ")))
}

fn highlight_tool_output(name: &str, out: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let norm = out.replace('\t', "    ");
    let diff = is_diff_like(name, &norm);
    let add_bg = Color32::from_rgb(0x12, 0x26, 0x1a);
    let del_bg = Color32::from_rgb(0x28, 0x15, 0x1b);
    let code_text = Color32::from_rgb(0xc5, 0xcd, 0xde);

    for (li, line) in norm.split('\n').enumerate() {
        if li > 0 {
            job.append("\n", 0.0, tool_fmt(DIM));
        }
        if diff && line.starts_with("+++") {
            job.append(line, 0.0, tool_fmt(GREEN));
        } else if diff && line.starts_with("---") {
            job.append(line, 0.0, tool_fmt(RED));
        } else if diff && line.starts_with("@@") {
            job.append(line, 0.0, tool_fmt(BLUE));
        } else if diff && line.starts_with('+') {
            let mut fmt = tool_fmt(GREEN);
            fmt.background = add_bg;
            job.append(line, 0.0, fmt);
        } else if diff && line.starts_with('-') {
            let mut fmt = tool_fmt(RED);
            fmt.background = del_bg;
            job.append(line, 0.0, fmt);
        } else if let Some((prefix, rest)) = split_line_prefix(line) {
            job.append(prefix, 0.0, tool_fmt(FAINT));
            job.append(rest, 0.0, tool_fmt(code_text));
        } else {
            job.append(line, 0.0, tool_fmt(DIM));
        }
    }
    job
}

fn tool_output(ui: &mut egui::Ui, c: &crate::openai::ToolCallMsg, out: &str) {
    if matches!(c.function.name.as_str(), "bash" | "edit" | "write") {
        let args = crate::tools::summarize_args(&c.function.name, &c.function.arguments);
        ui.label(RichText::new(format!("$ {}", short(&args, 400))).monospace().size(11.5).color(FAINT));
    }
    let shown: String = out.chars().take(4000).collect();
    egui::Frame::none()
        .fill(CODE_BG)
        .stroke(Stroke::new(1.0, LINE_SOFT))
        .rounding(8.0)
        .inner_margin(Margin::same(8.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::both()
                .id_salt(("tout", &c.id))
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if shown.is_empty() {
                        ui.add(egui::Label::new(RichText::new(l!("(empty)", "(порожньо)")).monospace().size(11.5).color(FAINT)).selectable(true));
                    } else {
                        let job = highlight_tool_output(&c.function.name, &shown);
                        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend).selectable(true));
                    }
                });
        });
}

fn live(app: &DamaskApp, ui: &mut egui::Ui) {
    let Some(run) = &app.run else { return };
    if run.session_id != app.active().id {
        return;
    }
    if !run.live_reason.is_empty() {
        ui.horizontal(|ui| {
            egui::Frame::none().inner_margin(Margin { left: 10.0, right: 0.0, top: 2.0, bottom: 2.0 }).show(ui, |ui| {
                ui.label(RichText::new(l!("✦ thinking…", "✦ думає…")).color(FAINT).size(12.0));
                let tail: String = {
                    let c: Vec<char> = run.live_reason.chars().collect();
                    c[c.len().saturating_sub(600)..].iter().collect()
                };
                ui.add(egui::Label::new(RichText::new(tail).italics().size(12.0).color(FAINT)).wrap());
            });
        });
        ui.add_space(6.0);
    }
    for (_, name, args, t0) in &run.pending {
        ui.horizontal(|ui| {
            egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, ACC.linear_multiply(0.5))).rounding(10.0).inner_margin(Margin::symmetric(12.0, 7.0)).show(ui, |ui| {
                ui.set_width(ui.available_width() - 8.0);
                ui.horizontal(|ui| {
                    spinner(ui);
                    ui.label(RichText::new(format!("{} {}", tool_icon(name), name)).monospace().size(12.0).color(BLUE));
                    ui.label(dim(short(&crate::tools::summarize_args(name, args), 60)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(faint(lf!("{:.0}s", "{:.0}с", t0.elapsed().as_secs_f32())));
                    });
                });
            });
        });
        ui.add_space(6.0);
    }
    ui.vertical(|ui| {
        {
            if run.live_text.is_empty() {
                ui.horizontal(|ui| {
                    mascot(ui, 22.0, app.mood(), "");
                    ui.label(RichText::new(short(&run.status, 80)).size(12.0).color(FAINT));
                });
            } else {
                markdown::render(ui, &run.live_text, 7_777_777);
                let t = ui.input(|i| i.time);
                if (t * 2.0) as i64 % 2 == 0 {
                    ui.label(RichText::new("▌").color(ACC));
                }
            }
        }
    });
}

fn error_card(app: &DamaskApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let Some(err) = app.active_error() else { return };
    if app.is_running() {
        return;
    }
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        egui::Frame::none().fill(Color32::from_rgb(0x1c, 0x14, 0x19)).stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x2a, 0x33))).rounding(14.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 8.0);
            ui.label(RichText::new(l!("Error", "Помилка")).color(RED).strong());
            ui.add(egui::Label::new(RichText::new(err).size(13.0).color(TX)).wrap());
            let conn = err.contains("з'єднання") || err.contains("HTTP") || err.contains("onnect");
            if conn {
                ui.label(faint(l!("Looks like the model server is not responding. Find another one or start a model.", "Схоже, сервер моделі не відповідає. Знайди інший або запусти модель.")));
            }
            ui.horizontal(|ui| {
                if chip(ui, l!("↻ Retry", "↻ Повторити"), false).clicked() {
                    actions.push(Action::Retry);
                }
                if chip(ui, l!("🔌 Connection", "🔌 Підключення"), false).clicked() {
                    actions.push(Action::OpenConnect);
                }
            });
        });
    });
}

#[cfg(test)]
mod visible_tests {
    #[test]
    fn strips_done_marker() {
        assert_eq!(super::strip_done("Тести пройшли.\nDONE"), "Тести пройшли.");
        assert_eq!(super::strip_done("**DONE**"), "✓ Done");
        assert_eq!(super::strip_done("done with it"), "done with it");
        assert_eq!(super::stage_label("All plan items are done. Verify"), "Checking the result");
        assert!(super::is_plan_execution("задача\n\n[Autonomous mode] Execute the existing todo plan now"));
        assert!(!super::is_plan_execution("задача\n\n[Autonomous mode] Work"));
    }

    #[test]
    fn hides_harness_instructions() {
        assert_eq!(super::visible_user_text("задача\n\n[Planning mode] Do NOT"), "задача");
        assert_eq!(super::visible_user_text("просто текст"), "просто текст");
    }

    #[test]
    fn extracts_media_tags() {
        let (clean, paths) = super::extract_media("Captured\n[MEDIA:C:\\tmp\\shot.png]\nDone");
        assert_eq!(clean, "Captured\nDone");
        assert_eq!(paths, vec!["C:\\tmp\\shot.png"]);
    }

    #[test]
    fn tool_icons_cover_new_tools() {
        assert_eq!(super::tool_icon("multi_edit"), "✎");
        assert_eq!(super::tool_icon("screenshot"), "📷");
        assert_eq!(super::tool_icon("show_image"), "🖼");
        assert_eq!(super::tool_icon("subagent"), "🔎");
    }

    #[test]
    fn chat_search_matches_user_assistant_and_tools() {
        use crate::openai::{FunctionCall, Message, ToolCallMsg};
        let mut h = vec![
            Message::system("sys prompt"),
            Message::auto_user("[image from screenshot]"),
            Message::user("fix the login bug\n\n[Planning mode] ignore"),
            Message::assistant("Checking auth module", Some(vec![ToolCallMsg {
                id: "c1".into(),
                kind: "function".into(),
                function: FunctionCall { name: "grep".into(), arguments: r#"{"pattern":"jwt"}"#.into() },
            }])),
            Message::tool("c1", "src/auth.rs:42: verify_token"),
        ];
        h[3].reasoning = Some("Let's inspect jwt validation".into());

        assert_eq!(super::count_search_matches(&h, "login", false), 1);
        assert_eq!(super::count_search_matches(&h, "ignore", false), 0); // hidden planning marker
        assert_eq!(super::count_search_matches(&h, "verify_token", false), 1); // tool output matched on assistant
        assert_eq!(super::count_search_matches(&h, "validation", false), 0); // reasoning hidden
        assert_eq!(super::count_search_matches(&h, "validation", true), 1); // reasoning visible
        assert_eq!(super::count_search_matches(&h, "screenshot", true), 0); // auto marker skipped
    }
}
