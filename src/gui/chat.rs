//! Стрічка чату.
use super::markdown;
use super::panels::short;
use super::theme::*;
use super::{Action, Conn, MkApp};
use crate::openai::Message;
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Stroke, Vec2};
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
        "edit" => "✎",
        "ls" => "📁",
        "grep" => "🔍",
        "todo" => "📋",
        "fetch" => "🌐",
        _ => "🔌",
    }
}

const SUGGEST: [(&str, &str); 4] = [
    ("⚗", "Запусти тести і виправ ті, що падають"),
    ("🔍", "Зроби код-ревʼю останнього коміту і виправ знайдене"),
    ("📄", "Вивчи проєкт і напиши README з командами запуску"),
    ("🗺", "Опиши архітектуру проєкту і створи AGENTS.md"),
];

pub fn show(app: &mut MkApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let visible: usize = app.active().history.iter().filter(|m| m.role != "system").count();
    if visible == 0 && !app.running_here() {
        empty_state(app, ui, actions);
        return;
    }
    egui::ScrollArea::vertical().id_salt(("chat", app.active().id)).stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
        let w = (ui.available_width() - 48.0).clamp(200.0, 780.0);
        let pad = ((ui.available_width() - w) / 2.0).max(24.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(w);
                ui.add_space(18.0);
                messages(app, ui, actions);
                live(app, ui);
                error_card(app, ui, actions);
                ui.add_space(14.0);
            });
        });
    });
}

fn empty_state(app: &mut MkApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let w = ui.available_width().min(560.0);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.2).max(20.0));
        ui.label(RichText::new("Чим займемось?").size(26.0).color(TX).family(bold_family()));
        ui.add_space(4.0);
        let folder = app.project.cwd.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| app.project.cwd.display().to_string());
        let r = ui.add(egui::Label::new(dim(format!("📁 {folder}"))).sense(egui::Sense::click()));
        if r.on_hover_text(format!("{}\nклік — вибрати іншу папку проєкту", app.project.cwd.display())).clicked() {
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
                            ui.label(dim("Шукаю локальний ШІ (Damask, PolyStrata, Ollama, LM Studio…)"));
                        });
                    } else {
                        ui.label(bold("ШІ не підключено", 14.0));
                        ui.label(faint("Запусти локальну модель або знайди сервер, що вже працює."));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if primary(ui, "🔍 Знайти й підключити").clicked() {
                                app.discover(true);
                            }
                            if chip(ui, "▶ Запустити модель…", false).clicked() {
                                app.cfg.show_right = true;
                                app.ui.tab = super::Tab::System;
                            }
                        });
                    }
                });
            });
            ui.add_space(14.0);
        }
        for (ic, text) in SUGGEST.iter() {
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
            ui.label(faint("Порада: AGENTS.md у папці проєкту дає агенту команди збірки й правила."));
        }
    });
}

fn messages(app: &MkApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let s = app.active();
    let h = &s.history;
    let results: HashMap<&str, &Message> = h.iter().filter(|m| m.role == "tool").filter_map(|m| m.tool_call_id.as_deref().map(|id| (id, m))).collect();
    let start = h.len().saturating_sub(app.ui.show_n);
    if start > 0 {
        ui.vertical_centered(|ui| {
            if chip(ui, format!("↑ показати раніші ({start})"), false).clicked() {
                actions.push(Action::ShowMore);
            }
        });
        ui.add_space(8.0);
    }
    let last_assistant = h.iter().rposition(|m| m.role == "assistant" && !m.content.as_text().is_empty());
    let busy = app.is_running();
    for (i, m) in h.iter().enumerate().skip(start) {
        match m.role.as_str() {
            "user" if m.auto => {
                let t = m.content.as_text();
                if t != "[image from read]" {
                    let stage = stage_label(&t);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("⟳").size(11.0).color(BLUE));
                        ui.label(faint(stage)).on_hover_text(short(&t, 600));
                    });
                    ui.add_space(6.0);
                }
            }
            "user" => user_bubble(ui, m, i, busy, actions),
            "assistant" => {
                if let Some(r) = m.reasoning.as_ref().filter(|_| app.cfg.ui.show_thinking) {
                    thinking(ui, r, m.ms, ("think", s.id, i));
                }
                let text = strip_done(&m.content.as_text());
                if !text.is_empty() {
                    assistant_card(ui, &text, i as u64 + s.id as u64 * 100_000, Some(i) == last_assistant && !busy, actions);
                }
                if let Some(calls) = &m.tool_calls {
                    tool_group(ui, calls, &results, (s.id, i));
                }
            }
            _ => {}
        }
    }
}

/// Коротка мітка етапу автономної роботи замість службового англійського промпту.
pub fn stage_label(t: &str) -> &'static str {
    if t.starts_with("All plan items are done") {
        "етап: перевірка результату (збірка, тести)"
    } else if t.contains("min remain") {
        "етап: покращення до кінця часу"
    } else if t.starts_with("Continue") {
        "етап: продовження плану"
    } else if t.contains("context") || t.contains("Summary") {
        "службове: стиснення контексту"
    } else {
        "автономний крок"
    }
}

/// Прибрати технічний маркер DONE з кінця відповіді.
pub fn strip_done(t: &str) -> String {
    let trimmed = t.trim_end();
    match trimmed.rsplit_once('\n') {
        Some((head, last)) if last.trim().trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("done") => head.trim_end().to_string(),
        None if trimmed.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("done") => "✓ Готово".to_string(),
        _ => t.to_string(),
    }
}

/// Текст запиту без службових інструкцій харнесу ([Planning mode], [Autonomous mode]).
pub fn visible_user_text(t: &str) -> &str {
    let cut = ["\n\n[Planning mode]", "\n\n[Autonomous mode]"].iter().filter_map(|m| t.find(m)).min();
    match cut {
        Some(i) => &t[..i],
        None => t,
    }
}

fn user_bubble(ui: &mut egui::Ui, m: &Message, i: usize, busy: bool, actions: &mut Vec<Action>) {
    let raw = m.content.as_text();
    let mode = if raw.contains("\n\n[Planning mode]") {
        Some("📋 планування")
    } else if raw.contains("\n\n[Autonomous mode]") {
        Some("⟳ автономне виконання")
    } else {
        None
    };
    let text = visible_user_text(&raw).to_string();
    let imgs = m.content.image_count();
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let max = ui.available_width() * 0.8;
        let r = egui::Frame::none()
            .fill(CARD2)
            .rounding(16.0)
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_max_width(max);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.add(egui::Label::new(RichText::new(&text).size(14.0).color(TX)).wrap());
                    if let Some(mode) = mode {
                        ui.label(RichText::new(mode).size(11.0).color(BLUE));
                    }
                });
                if imgs > 0 {
                    ui.label(faint(format!("🖼 {imgs} зображ.")));
                }
            })
            .response;
        if !busy && ui.rect_contains_pointer(r.rect.expand(4.0)) {
            ui.vertical(|ui| {
                if icon(ui, "✏", "Редагувати: повернути текст у поле вводу і прибрати все після нього").clicked() {
                    actions.push(Action::EditFrom(i));
                }
                if icon(ui, "⧉", "Копіювати").clicked() {
                    actions.push(Action::Copy(text.clone()));
                }
            });
        }
    });
    ui.add_space(12.0);
}

fn assistant_card(ui: &mut egui::Ui, text: &str, salt: u64, last: bool, actions: &mut Vec<Action>) {
    let r = ui.vertical(|ui| {
        ui.set_max_width(ui.available_width());
        markdown::render(ui, text, salt);
    });
    let hovered = ui.rect_contains_pointer(r.response.rect.expand2(Vec2::new(0.0, 14.0)));
    // дії під відповіддю: видно на останній або при наведенні; місце резервується, щоб нічого не стрибало
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        if hovered || last {
            if icon(ui, "⧉", "Копіювати відповідь").clicked() {
                actions.push(Action::Copy(text.to_string()));
            }
            if last && icon(ui, "↻", "Згенерувати відповідь заново").clicked() {
                actions.push(Action::Retry);
            }
        }
    });
    ui.add_space(6.0);
}

fn thinking(ui: &mut egui::Ui, text: &str, ms: u64, salt: impl std::hash::Hash) {
    ui.horizontal(|ui| {
        let label = if ms > 0 { format!("✦ Думало · {:.1}с", ms as f32 / 1000.0) } else { "✦ Думало".into() };
        egui::CollapsingHeader::new(RichText::new(label).color(FAINT).size(12.0)).id_salt(salt).default_open(false).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).italics().size(12.0).color(DIM)).wrap());
        });
    });
}

fn tool_group(ui: &mut egui::Ui, calls: &[crate::openai::ToolCallMsg], results: &HashMap<&str, &Message>, salt: (u32, usize)) {
    let n = calls.len();
    let ok = calls.iter().filter(|c| results.get(c.id.as_str()).map(|r| !is_error_output(&r.content.as_text())).unwrap_or(false)).count();
    let failed = calls.iter().filter(|c| results.get(c.id.as_str()).map(|r| is_error_output(&r.content.as_text())).unwrap_or(false)).count();
    let total_ms: u64 = calls.iter().filter_map(|c| results.get(c.id.as_str()).map(|r| r.ms)).sum();
    let names: Vec<&str> = calls.iter().map(|c| c.function.name.as_str()).collect();
    ui.horizontal(|ui| {
        egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::symmetric(10.0, 4.0)).show(ui, |ui| {
            ui.set_width(ui.available_width() - 8.0);
            let mut head = format!("{}  ·  ", short(&names.join(", "), 50));
            head.push_str(&format!("{ok}/{n} ✓"));
            if failed > 0 {
                head.push_str(&format!("  ·  {failed} ✗"));
            }
            head.push_str(&format!("  ·  {:.1}с", total_ms as f32 / 1000.0));
            egui::CollapsingHeader::new(RichText::new(head).size(12.5).color(if failed > 0 { YELLOW } else { DIM })).id_salt(("tools", salt)).default_open(false).show(ui, |ui| {
                for c in calls {
                    let res = results.get(c.id.as_str());
                    let out = res.map(|r| r.content.as_text()).unwrap_or_default();
                    let bad = is_error_output(&out);
                    let status = match res {
                        None => "…".to_string(),
                        Some(r) => format!("{} {:.1}с", if bad { "✗" } else { "✓" }, r.ms as f32 / 1000.0),
                    };
                    let line = format!("{} {}  {}   {status}", tool_icon(&c.function.name), c.function.name, short(&crate::tools::summarize_args(&c.function.name, &c.function.arguments), 70));
                    egui::CollapsingHeader::new(RichText::new(line).monospace().size(12.0).color(if bad { RED } else { BLUE })).id_salt(("tool", &c.id)).default_open(false).show(ui, |ui| {
                        if c.function.name == "bash" || c.function.name == "edit" || c.function.name == "write" {
                            let args = crate::tools::summarize_args(&c.function.name, &c.function.arguments);
                            ui.label(RichText::new(format!("$ {}", short(&args, 400))).monospace().size(11.5).color(FAINT));
                        }
                        let shown: String = out.chars().take(4000).collect();
                        egui::Frame::none().fill(CODE_BG).rounding(8.0).inner_margin(Margin::same(8.0)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(if shown.is_empty() { "(порожньо)".into() } else { shown }).monospace().size(11.5).color(DIM)).wrap());
                        });
                    });
                }
            });
        });
    });
    ui.add_space(10.0);
}

fn live(app: &MkApp, ui: &mut egui::Ui) {
    let Some(run) = &app.run else { return };
    if run.session_id != app.active().id {
        return;
    }
    if !run.live_reason.is_empty() {
        ui.horizontal(|ui| {
            egui::Frame::none().inner_margin(Margin { left: 10.0, right: 0.0, top: 2.0, bottom: 2.0 }).show(ui, |ui| {
                ui.label(RichText::new("✦ думає…").color(FAINT).size(12.0));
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
                        ui.label(faint(format!("{:.0}с", t0.elapsed().as_secs_f32())));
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
                    spinner(ui);
                    ui.label(RichText::new(short(&run.status, 80)).italics().color(DIM));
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

fn error_card(app: &MkApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let Some(err) = &app.last_error else { return };
    if app.is_running() {
        return;
    }
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        egui::Frame::none().fill(Color32::from_rgb(0x1c, 0x14, 0x19)).stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x2a, 0x33))).rounding(14.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 8.0);
            ui.label(RichText::new("Помилка").color(RED).strong());
            ui.add(egui::Label::new(RichText::new(err).size(13.0).color(TX)).wrap());
            let conn = err.contains("з'єднання") || err.contains("HTTP") || err.contains("onnect");
            if conn {
                ui.label(faint("Схоже, сервер моделі не відповідає. Знайди інший або запусти модель."));
            }
            ui.horizontal(|ui| {
                if chip(ui, "↻ Повторити", false).clicked() {
                    actions.push(Action::Retry);
                }
                if chip(ui, "🔌 Підключення", false).clicked() {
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
        assert_eq!(super::strip_done("**DONE**"), "✓ Готово");
        assert_eq!(super::strip_done("done with it"), "done with it");
        assert_eq!(super::stage_label("All plan items are done. Verify"), "етап: перевірка результату (збірка, тести)");
    }

    #[test]
    fn hides_harness_instructions() {
        assert_eq!(super::visible_user_text("задача\n\n[Planning mode] Do NOT"), "задача");
        assert_eq!(super::visible_user_text("просто текст"), "просто текст");
    }
}
