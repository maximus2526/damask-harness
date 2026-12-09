//! UI мультиагентного режиму Оркестратора (DAG-планування, воркери, живий моніторинг, підсумок).
use super::dialogs::modal_pub;
use super::markdown;
use super::panels::short;
use super::theme::*;
use super::DamaskApp;
use crate::config::{default_provider_presets, OrchestraWorker, ProviderProfile};
use crate::orchestra::{OrchEvent, OrchTaskStatus};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Stroke, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

const ROLES: [&str; 4] = ["coder", "researcher", "verifier", "reviewer"];

fn status_badge(st: &OrchTaskStatus) -> (String, Color32) {
    match st {
        OrchTaskStatus::Pending => (l!("⏳ Pending", "⏳ Очікує").into(), DIM),
        OrchTaskStatus::Running => (l!("▶ Running", "▶ Виконується").into(), BLUE),
        OrchTaskStatus::Verifying => (l!("🔍 Verifying", "🔍 Перевірка").into(), YELLOW),
        OrchTaskStatus::Retrying(n) => (lf!("↻ Retry #{n}", "↻ Повтор #{n}"), YELLOW),
        OrchTaskStatus::Done => (l!("✓ Done", "✓ Готово").into(), GREEN),
        OrchTaskStatus::Failed(_) => (l!("✗ Failed", "✗ Помилка").into(), RED),
        OrchTaskStatus::Skipped => (l!("⏭ Skipped", "⏭ Пропущено").into(), FAINT),
    }
}

fn quick_providers(app: &DamaskApp) -> Vec<ProviderProfile> {
    let mut list = Vec::new();
    list.push(ProviderProfile {
        name: format!("{} ({})", l!("Current API", "Поточний API"), app.server_name()),
        base_url: app.cfg.api.base_url.clone(),
        api_key: app.cfg.api.api_key.clone(),
        model: app.active().model.clone(),
        ctx_tokens: app.cfg.api.ctx_tokens,
        curated_models: Vec::new(),
    });
    for p in &app.cfg.providers {
        list.push(p.clone());
    }
    for p in default_provider_presets() {
        if !list.iter().any(|x| x.name == p.name) {
            list.push(p);
        }
    }
    list
}

fn spawn_plan(app: &mut DamaskApp, ctx: &egui::Context) {
    let goal = app.orch.goal.trim().to_string();
    if goal.is_empty() {
        app.toast(l!("Enter a task goal first", "Спершу введи мету задачі"));
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    app.orch.rx = Some(rx);
    app.orch.cancel = cancel.clone();
    app.orch.planning = true;
    app.orch.running = false;
    app.orch.error = None;
    app.orch.summary = None;
    app.orch.status = l!("Planning task DAG…", "Планування DAG задачі…").into();

    let cwd = app.active().cwd_path();
    let sessions = std::mem::take(&mut app.cfg.sessions);
    let mut cfg = app.cfg.clone();
    app.cfg.sessions = sessions;
    // Передаємо лише активну сесію для визначення моделі/thinking
    cfg.sessions = vec![app.active().clone()];
    cfg.active = 0;
    let orch = app.cfg.orchestra.clone();
    let ctx2 = ctx.clone();

    std::thread::Builder::new()
        .name("orch-plan".into())
        .spawn(move || {
            if let Err(e) = crate::orchestra::plan_task(&goal, &cwd, &cfg, &orch, cancel, &tx) {
                let _ = tx.send(OrchEvent::Error(e));
            }
            ctx2.request_repaint();
        })
        .ok();
}

fn spawn_execute(app: &mut DamaskApp, ctx: &egui::Context) {
    let Some(plan) = app.orch.plan.clone() else {
        app.toast(l!("Generate a DAG plan first", "Спершу згенеруй DAG-план"));
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    app.orch.rx = Some(rx);
    app.orch.cancel = cancel.clone();
    app.orch.running = true;
    app.orch.planning = false;
    app.orch.error = None;
    app.orch.summary = None;
    app.orch.logs.clear();
    app.orch.states.clear();
    for t in &plan.tasks {
        app.orch.states.insert(t.id.clone(), (OrchTaskStatus::Pending, String::new(), String::new()));
    }
    app.orch.status = l!("Starting Orchestra…", "Запуск Оркестратора…").into();

    let cwd = app.active().cwd_path();
    let sessions = std::mem::take(&mut app.cfg.sessions);
    let mut cfg = app.cfg.clone();
    app.cfg.sessions = sessions;
    cfg.sessions = vec![app.active().clone()];
    cfg.active = 0;
    let orch = app.cfg.orchestra.clone();
    let mcp = app.mcp.clone();
    let ctx2 = ctx.clone();

    std::thread::Builder::new()
        .name("orch-run".into())
        .spawn(move || {
            crate::orchestra::execute_plan(&plan, &cwd, &cfg, &orch, &mcp, cancel, &tx);
            ctx2.request_repaint();
        })
        .ok();
}

pub fn show(app: &mut DamaskApp, ctx: &egui::Context) {
    let w = (ctx.screen_rect().width() - 48.0).clamp(640.0, 1040.0);
    let max_h = (ctx.screen_rect().height() - 150.0).clamp(440.0, 760.0);
    let mut cfg_changed = false;
    let mut do_plan = false;
    let mut do_run = false;
    let mut do_stop = false;
    let mut do_clear = false;
    let mut copy_summary: Option<String> = None;

    let close = modal_pub(ctx, "orchestra_modal", l!("🎼 Multi-Agent Orchestra", "🎼 Мультиагентний Оркестратор"), w, |ui| {
        let busy = app.orch.running || app.orch.planning;
        let providers = quick_providers(app);

        egui::ScrollArea::vertical().id_salt("orch_scroll").min_scrolled_height(max_h).max_height(max_h).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);

            // 1. Конфігурація Оркестратора
            egui::CollapsingHeader::new(RichText::new(lf!(
                "🎯 Orchestrator: {} · {}",
                "🎯 Оркестратор: {} · {}",
                short(&app.cfg.orchestra.orchestrator_name, 24),
                if app.cfg.orchestra.orchestrator_model.is_empty() {
                    l!("(session model)", "(модель сесії)")
                } else {
                    app.cfg.orchestra.orchestrator_model.as_str()
                }
            )).size(13.0).color(TX))
            .id_salt("orch_cfg_hdr")
            .default_open(false)
            .show(ui, |ui| {
                egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(10.0).inner_margin(Margin::same(10.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(dim(l!("Quick fill:", "Швидке заповнення:")));
                        dropdown(ui, "orch_prov_pick", RichText::new(l!("Choose provider / preset", "Вибрати провайдер / пресет")).size(12.0).color(TX), "", |ui| {
                            for p in &providers {
                                if ui.button(&p.name).clicked() {
                                    app.cfg.orchestra.orchestrator_name = p.name.clone();
                                    app.cfg.orchestra.orchestrator_base_url = p.base_url.clone();
                                    if !p.api_key.is_empty() {
                                        app.cfg.orchestra.orchestrator_api_key = p.api_key.clone();
                                    }
                                    if !p.model.is_empty() {
                                        app.cfg.orchestra.orchestrator_model = p.model.clone();
                                    }
                                    if p.ctx_tokens > 0 {
                                        app.cfg.orchestra.orchestrator_ctx = p.ctx_tokens;
                                    }
                                    cfg_changed = true;
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("orch_grid").num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
                        ui.label(dim(l!("Base URL", "Base URL")));
                        cfg_changed |= ui.add(egui::TextEdit::singleline(&mut app.cfg.orchestra.orchestrator_base_url).desired_width(380.0)).changed();
                        ui.end_row();
                        ui.label(dim(l!("API Key", "API-ключ")));
                        cfg_changed |= ui.add(egui::TextEdit::singleline(&mut app.cfg.orchestra.orchestrator_api_key).password(true).desired_width(380.0).hint_text(l!("optional", "необов'язково"))).changed();
                        ui.end_row();
                        ui.label(dim(l!("Model", "Модель")));
                        cfg_changed |= ui.add(egui::TextEdit::singleline(&mut app.cfg.orchestra.orchestrator_model).desired_width(380.0).hint_text(l!("empty = session model", "порожньо = модель сесії"))).changed();
                        ui.end_row();
                    });
                });
            });

            ui.add_space(4.0);

            // 2. Воркери
            let enabled_n = app.cfg.orchestra.workers.iter().filter(|x| x.enabled).count();
            egui::CollapsingHeader::new(RichText::new(lf!(
                "👷 Workers ({}/{})",
                "👷 Воркери ({}/{})",
                enabled_n,
                app.cfg.orchestra.workers.len()
            )).size(13.0).color(TX))
            .id_salt("orch_workers_hdr")
            .default_open(app.cfg.orchestra.workers.is_empty())
            .show(ui, |ui| {
                let mut rm_worker: Option<usize> = None;
                for (wi, wk) in app.cfg.orchestra.workers.iter_mut().enumerate() {
                    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE_SOFT)).rounding(9.0).inner_margin(Margin::symmetric(10.0, 7.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            cfg_changed |= ui.checkbox(&mut wk.enabled, "").changed();
                            cfg_changed |= ui.add(egui::TextEdit::singleline(&mut wk.name).desired_width(130.0).hint_text(l!("name", "ім'я"))).changed();
                            egui::ComboBox::from_id_salt(("orch_role", wi))
                                .selected_text(&wk.role)
                                .width(100.0)
                                .show_ui(ui, |ui| {
                                    for r in ROLES {
                                        if ui.selectable_label(wk.role == r, r).clicked() {
                                            wk.role = r.to_string();
                                            cfg_changed = true;
                                        }
                                    }
                                });
                            cfg_changed |= ui.add(egui::TextEdit::singleline(&mut wk.model).desired_width(170.0).hint_text(l!("model", "модель"))).changed();
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon(ui, "🗑", l!("Remove worker", "Видалити воркера")).clicked() {
                                    rm_worker = Some(wi);
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.add_space(26.0);
                            ui.label(faint("URL"));
                            cfg_changed |= ui.add(egui::TextEdit::singleline(&mut wk.base_url).desired_width(240.0)).changed();
                            ui.label(faint("Key"));
                            cfg_changed |= ui.add(egui::TextEdit::singleline(&mut wk.api_key).password(true).desired_width(150.0).hint_text(l!("optional", "необов'язково"))).changed();
                        });
                    });
                    ui.add_space(3.0);
                }
                if let Some(wi) = rm_worker {
                    app.cfg.orchestra.workers.remove(wi);
                    cfg_changed = true;
                }
                if app.cfg.orchestra.workers.is_empty() {
                    ui.label(faint(l!("No custom workers yet — the active session API will be used as a default worker.", "Кастомних воркерів ще немає — буде використано активне API сесії як воркер за замовчуванням.")));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    dropdown(ui, "orch_add_wk", RichText::new(l!("+ Add Worker", "+ Додати воркера")).size(12.5).color(TX), "", |ui| {
                        for p in &providers {
                            if ui.button(&p.name).clicked() {
                                let idx = app.cfg.orchestra.workers.len() + 1;
                                app.cfg.orchestra.workers.push(OrchestraWorker {
                                    name: format!("Worker {idx} ({})", short(&p.name, 16)),
                                    role: "coder".into(),
                                    base_url: p.base_url.clone(),
                                    api_key: p.api_key.clone(),
                                    model: p.model.clone(),
                                    ctx_tokens: p.ctx_tokens,
                                    enabled: true,
                                });
                                cfg_changed = true;
                                ui.close_menu();
                            }
                        }
                    });
                });
            });

            ui.add_space(6.0);

            // 3. Опції виконання
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                cfg_changed |= ui.checkbox(&mut app.cfg.orchestra.use_worktrees, l!("Git Worktree isolation", "Ізоляція Git Worktree")).changed();
                cfg_changed |= ui.checkbox(&mut app.cfg.orchestra.auto_verify, l!("Auto-verify", "Автоперевірка")).changed();
                ui.horizontal(|ui| {
                    ui.label(dim(l!("Max retries:", "Макс. повторів:")));
                    cfg_changed |= ui.add(egui::DragValue::new(&mut app.cfg.orchestra.max_retries).range(0..=4)).changed();
                });
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // 4. Мета задачі та керування
            ui.label(bold(l!("Task Goal", "Мета задачі"), 13.0));
            ui.add_space(3.0);
            ui.add_enabled(
                !busy,
                egui::TextEdit::multiline(&mut app.orch.goal)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(l!("Describe the engineering goal to decompose into parallel subtasks…", "Опиши інженерну задачу для розбиття на паралельні підзадачі…")),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!busy && !app.orch.goal.trim().is_empty(), |ui| {
                    if chip(ui, l!("📋 Plan DAG", "📋 Спланувати DAG"), false).clicked() {
                        do_plan = true;
                    }
                });
                ui.add_enabled_ui(!busy && app.orch.plan.is_some(), |ui| {
                    if primary(ui, l!("▶ Run Orchestra", "▶ Запустити Оркестратор")).clicked() {
                        do_run = true;
                    }
                });
                if busy {
                    if paint_btn(ui, RichText::new(l!("⏹ Stop", "⏹ Зупинити")).size(12.5), RED, Some(CARD2), HOVER2, Stroke::new(1.0, LINE), 8.0, 0.0).clicked() {
                        do_stop = true;
                    }
                } else if (app.orch.plan.is_some() || app.orch.summary.is_some() || app.orch.error.is_some())
                    && chip(ui, l!("Clear", "Очистити"), false).clicked()
                {
                    do_clear = true;
                }
                if busy {
                    spinner(ui);
                }
                if !app.orch.status.is_empty() {
                    ui.label(dim(&app.orch.status));
                }
            });

            if let Some(err) = &app.orch.error {
                ui.add_space(6.0);
                egui::Frame::none()
                    .fill(Color32::from_rgb(0x1c, 0x14, 0x19))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x2a, 0x33)))
                    .rounding(9.0)
                    .inner_margin(Margin::symmetric(10.0, 7.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(err).size(12.0).color(RED)).wrap());
                    });
            }

            // 5. Живі DAG-картки
            if let Some(plan) = &app.orch.plan {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(bold(lf!("DAG Plan ({} tasks)", "План DAG ({} задач)", plan.tasks.len()), 13.5));
                    if !plan.summary.is_empty() {
                        ui.label(faint(short(&plan.summary, 90)));
                    }
                });
                ui.add_space(4.0);
                for task in &plan.tasks {
                    let (st, worker_name, detail) = app
                        .orch
                        .states
                        .get(&task.id)
                        .cloned()
                        .unwrap_or_else(|| (OrchTaskStatus::Pending, String::new(), String::new()));
                    let (badge, col) = status_badge(&st);
                    let assigned = if !worker_name.is_empty() {
                        worker_name
                    } else {
                        app.cfg
                            .orchestra
                            .workers
                            .iter()
                            .filter(|w| w.enabled)
                            .nth(task.worker_idx)
                            .map(|w| w.name.clone())
                            .unwrap_or_else(|| l!("Default Worker", "Стандартний воркер").into())
                    };
                    egui::Frame::none()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, if matches!(st, OrchTaskStatus::Running | OrchTaskStatus::Verifying) { BLUE } else { LINE_SOFT }))
                        .rounding(10.0)
                        .inner_margin(Margin::symmetric(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&badge).size(11.5).color(col));
                                ui.label(RichText::new(&task.id).monospace().size(11.5).color(FAINT));
                                ui.label(bold(&task.title, 12.5));
                                ui.label(RichText::new(&task.role).monospace().size(11.0).color(BLUE));
                                ui.label(faint(format!("· {assigned}")));
                            });
                            if !task.depends_on.is_empty() || !task.target_files.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    if !task.depends_on.is_empty() {
                                        ui.label(faint(lf!("deps: {}", "залежить від: {}", task.depends_on.join(", "))));
                                    }
                                    if !task.target_files.is_empty() {
                                        ui.label(faint(lf!("files: {}", "файли: {}", task.target_files.join(", "))));
                                    }
                                });
                            }
                            if let Some(vc) = &task.verify_cmd {
                                ui.label(RichText::new(format!("✓ verify: {vc}")).monospace().size(11.0).color(DIM));
                            }
                            if !detail.is_empty() && detail != task.title {
                                ui.add(egui::Label::new(RichText::new(short(&detail, 240)).size(11.5).color(if matches!(st, OrchTaskStatus::Failed(_)) { RED } else { DIM })).wrap());
                            }
                            if let Some(lines) = app.orch.logs.get(&task.id) {
                                if !lines.is_empty() {
                                    egui::CollapsingHeader::new(RichText::new(lf!("Live logs ({})", "Живі логи ({})", lines.len())).size(11.0).color(FAINT))
                                        .id_salt(("orch_log", &task.id))
                                        .default_open(false)
                                        .show(ui, |ui| {
                                            egui::Frame::none().fill(CODE_BG).rounding(6.0).inner_margin(Margin::same(6.0)).show(ui, |ui| {
                                                egui::ScrollArea::vertical().id_salt(("orch_log_sc", &task.id)).max_height(130.0).show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    let joined = lines.join("\n");
                                                    ui.add(egui::Label::new(RichText::new(joined).monospace().size(11.0).color(DIM)).selectable(true).wrap());
                                                });
                                            });
                                        });
                                }
                            }
                        });
                    ui.add_space(4.0);
                }
            }

            // 6. Фінальний підсумок
            if let Some(summary) = &app.orch.summary {
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(bold(l!("Final Summary", "Фінальний підсумок"), 13.5));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if chip(ui, l!("⧉ Copy", "⧉ Копіювати"), false).clicked() {
                            copy_summary = Some(summary.clone());
                        }
                    });
                });
                ui.add_space(4.0);
                egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0, LINE)).rounding(10.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    markdown::render(ui, summary, 9_999_123);
                });
            }
        });
    });

    if cfg_changed {
        app.save_cfg();
    }
    if do_plan {
        spawn_plan(app, ctx);
    }
    if do_run {
        spawn_execute(app, ctx);
    }
    if do_stop {
        app.orch.cancel.store(true, Ordering::Relaxed);
        app.orch.status = l!("Stopping…", "Зупиняю…").into();
    }
    if do_clear {
        app.orch.plan = None;
        app.orch.states.clear();
        app.orch.logs.clear();
        app.orch.summary = None;
        app.orch.error = None;
        app.orch.status.clear();
    }
    if let Some(s) = copy_summary {
        ctx.copy_text(s);
        app.toast(l!("Summary copied", "Підсумок скопійовано"));
    }
    if close {
        app.ui.orchestra = false;
    }
}
