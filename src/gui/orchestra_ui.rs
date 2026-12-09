//! UI мультиагентного режиму Оркестратора (Mission Control: DAG-хвилі, воркери, живий моніторинг, підсумок).
use super::dialogs::modal_pub;
use super::markdown;
use super::panels::short;
use super::theme::*;
use super::DamaskApp;
use crate::config::{default_provider_presets, OrchestraWorker, ProviderProfile};
use crate::orchestra::{OrchEvent, OrchTask, OrchTaskStatus};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Rounding, Stroke, Vec2};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

const ROLES: [&str; 4] = ["coder", "researcher", "verifier", "reviewer"];

fn role_color(role: &str) -> Color32 {
    match role {
        "researcher" => Color32::from_rgb(0xa7, 0x8b, 0xfa),
        "verifier" => GREEN,
        "reviewer" => YELLOW,
        _ => BLUE,
    }
}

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

fn badge_pill(ui: &mut egui::Ui, text: &str, col: Color32, mono: bool) {
    egui::Frame::none()
        .fill(col.linear_multiply(0.14))
        .stroke(Stroke::new(1.0, col.linear_multiply(0.45)))
        .rounding(Rounding::same(99.0))
        .inner_margin(Margin::symmetric(7.0, 2.0))
        .show(ui, |ui| {
            let mut rt = RichText::new(text).size(11.0).color(col);
            if mono {
                rt = rt.monospace();
            }
            ui.label(rt);
        });
}

fn meta_pill(ui: &mut egui::Ui, text: &str, mono: bool, col: Color32) {
    egui::Frame::none()
        .fill(CARD2)
        .stroke(Stroke::new(1.0, LINE_SOFT))
        .rounding(Rounding::same(6.0))
        .inner_margin(Margin::symmetric(6.0, 2.0))
        .show(ui, |ui| {
            let mut rt = RichText::new(text).size(10.5).color(col);
            if mono {
                rt = rt.monospace();
            }
            ui.label(rt);
        });
}

fn norm_url(u: &str) -> String {
    u.trim().trim_end_matches('/').replace("://localhost", "://127.0.0.1")
}

fn curated_for_url(base_url: &str, providers: &[ProviderProfile]) -> Vec<String> {
    let norm = norm_url(base_url);
    if norm.is_empty() {
        return Vec::new();
    }
    providers
        .iter()
        .find(|p| norm_url(&p.base_url) == norm && !p.curated_models.is_empty())
        .map(|p| p.curated_models.clone())
        .unwrap_or_default()
}

fn connected_providers(app: &DamaskApp) -> Vec<(ProviderProfile, &'static str)> {
    let presets = default_provider_presets();
    let mut list: Vec<(ProviderProfile, &'static str)> = Vec::new();

    let mut cur_curated = curated_for_url(&app.cfg.api.base_url, &app.cfg.providers);
    if cur_curated.is_empty() {
        cur_curated = curated_for_url(&app.cfg.api.base_url, &presets);
    }
    list.push((
        ProviderProfile {
            name: format!("{} ({})", l!("Current", "Поточний"), app.server_name()),
            base_url: app.cfg.api.base_url.clone(),
            api_key: app.cfg.api.api_key.clone(),
            model: app.active().model.clone(),
            ctx_tokens: app.cfg.api.ctx_tokens,
            curated_models: cur_curated,
        },
        "active",
    ));

    for p in &app.cfg.providers {
        let tag = if !p.api_key.trim().is_empty() || is_local_url(&p.base_url) {
            "saved"
        } else {
            "nokey"
        };
        list.push((p.clone(), tag));
    }

    for f in &app.found {
        let fn_url = norm_url(&f.base);
        if fn_url.is_empty() || list.iter().any(|(x, _)| norm_url(&x.base_url) == fn_url) {
            continue;
        }
        list.push((
            ProviderProfile {
                name: f.name.clone(),
                base_url: f.base.clone(),
                api_key: String::new(),
                model: f.models.first().cloned().unwrap_or_default(),
                ctx_tokens: 32768,
                curated_models: f.models.clone(),
            },
            "local",
        ));
    }

    list
}

fn provider_tag_icon(p: &ProviderProfile, tag: &str) -> &'static str {
    match tag {
        "active" => "● ",
        "saved" if !p.api_key.trim().is_empty() => "🔑 ",
        "saved" | "local" => "🖥 ",
        _ => "⚠ ",
    }
}

fn short_host(url: &str) -> String {
    let s = url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .trim_end_matches("/v1");
    if s.is_empty() {
        l!("session", "сесія").into()
    } else {
        short(s, 22)
    }
}

fn apply_orchestrator_provider(app: &mut DamaskApp, p: &ProviderProfile, overwrite_empty_key: bool) {
    let url_changed = norm_url(&app.cfg.orchestra.orchestrator_base_url) != norm_url(&p.base_url);
    app.cfg.orchestra.orchestrator_name = p.name.clone();
    app.cfg.orchestra.orchestrator_base_url = p.base_url.clone();
    if !p.api_key.is_empty() || (overwrite_empty_key && (is_local_url(&p.base_url) || url_changed)) {
        app.cfg.orchestra.orchestrator_api_key = p.api_key.clone();
    }
    if !p.model.is_empty() {
        app.cfg.orchestra.orchestrator_model = p.model.clone();
    }
    if p.ctx_tokens > 0 {
        app.cfg.orchestra.orchestrator_ctx = p.ctx_tokens;
    }
}

fn model_suggestions(
    base_url: &str,
    connected: &[(ProviderProfile, &'static str)],
    all_provs: &[ProviderProfile],
    session_url: &str,
    session_models: &[String],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |m: &str| {
        if out.len() < 8 && !m.is_empty() && !out.iter().any(|x| x == m) {
            out.push(m.to_string());
        }
    };
    let norm = norm_url(base_url);
    if !norm.is_empty() {
        for (p, _) in connected {
            if norm_url(&p.base_url) == norm {
                for m in &p.curated_models {
                    push_unique(m);
                }
            }
        }
        if let Some(curated) = matching_curated(base_url, all_provs) {
            for m in curated {
                push_unique(m);
            }
        }
        if norm == session_url {
            for m in session_models {
                push_unique(m);
            }
        }
    }
    out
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

fn matching_curated<'a>(base_url: &str, providers: &'a [ProviderProfile]) -> Option<&'a [String]> {
    let norm = norm_url(base_url);
    if norm.is_empty() {
        return None;
    }
    providers
        .iter()
        .find(|p| norm_url(&p.base_url) == norm && !p.curated_models.is_empty())
        .map(|p| p.curated_models.as_slice())
}

/// Групує індекси задач у топологічні хвилі виконання на основі `depends_on`.
pub fn compute_waves(tasks: &[OrchTask]) -> Vec<Vec<usize>> {
    if tasks.is_empty() {
        return Vec::new();
    }
    let idx: HashMap<&str, usize> = tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut wave = vec![0usize; tasks.len()];
    for _ in 0..tasks.len() {
        let mut changed = false;
        for (i, t) in tasks.iter().enumerate() {
            let mut max_dep: Option<usize> = None;
            for dep in &t.depends_on {
                if let Some(&di) = idx.get(dep.as_str()) {
                    if di != i {
                        max_dep = Some(max_dep.map_or(wave[di], |m| m.max(wave[di])));
                    }
                }
            }
            if let Some(m) = max_dep {
                let next_w = (m + 1).min(tasks.len());
                if next_w > wave[i] {
                    wave[i] = next_w;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let max_wave = wave.iter().copied().max().unwrap_or(0);
    let mut groups = Vec::with_capacity(max_wave + 1);
    for w in 0..=max_wave {
        let grp: Vec<usize> = (0..tasks.len()).filter(|&i| wave[i] == w).collect();
        if !grp.is_empty() {
            groups.push(grp);
        }
    }
    groups
}

fn spawn_plan(app: &mut DamaskApp, ctx: &egui::Context) {
    let goal = app.orch.goal.trim().to_string();
    if goal.is_empty() {
        app.orch.auto_run_after_plan = false;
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

pub fn start_execute(app: &mut DamaskApp, ctx: &egui::Context) {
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

fn session_worker(app: &DamaskApp, name: String, role: &str) -> OrchestraWorker {
    let (base_url, api_key, model, ctx_tokens) = if !app.cfg.api.base_url.trim().is_empty() {
        (
            app.cfg.api.base_url.clone(),
            app.cfg.api.api_key.clone(),
            app.active().model.clone(),
            app.cfg.api.ctx_tokens,
        )
    } else if let Some(p) = app.cfg.providers.first() {
        (p.base_url.clone(), p.api_key.clone(), p.model.clone(), p.ctx_tokens)
    } else {
        ("http://127.0.0.1:8080/v1".into(), String::new(), String::new(), 32768)
    };
    OrchestraWorker {
        name,
        role: role.into(),
        base_url,
        api_key,
        model,
        ctx_tokens,
        enabled: true,
    }
}

fn is_local_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains("127.0.0.1") || u.contains("localhost")
}

#[derive(Default)]
struct UiActions {
    cfg_changed: bool,
    do_plan: bool,
    do_run: bool,
    do_stop: bool,
    do_clear: bool,
    open_model_settings: bool,
    copy_summary: Option<String>,
    send_to_chat: Option<String>,
}

pub fn show(app: &mut DamaskApp, ctx: &egui::Context) {
    let w = (ctx.screen_rect().width() - 56.0).clamp(680.0, 1020.0);
    let max_h = (ctx.screen_rect().height() - 210.0).clamp(400.0, 690.0);
    let mut act = UiActions::default();

    let close = modal_pub(ctx, "orchestra_modal", l!("🎼 Multi-Agent Orchestra", "🎼 Мультиагентний Оркестратор"), w, |ui| {
        let busy = app.orch.running || app.orch.planning;
        let enabled_workers_n = app.cfg.orchestra.workers.iter().filter(|x| x.enabled).count();

        // Pinned Top Switcher Bar (OUTSIDE ScrollArea)
        ui.horizontal(|ui| {
            let mission_lbl = l!("🎯 Mission & DAG", "🎯 Місія і DAG");
            if chip(ui, mission_lbl, app.orch.view_tab == 0).clicked() {
                app.orch.view_tab = 0;
            }
            let team_lbl = lf!("👥 Team & Settings ({})", "👥 Команда і налаштування ({})", enabled_workers_n);
            if chip(ui, team_lbl, app.orch.view_tab == 1).clicked() {
                app.orch.view_tab = 1;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(plan) = &app.orch.plan {
                    let total = plan.tasks.len();
                    let done = plan
                        .tasks
                        .iter()
                        .filter(|t| matches!(app.orch.states.get(&t.id), Some((OrchTaskStatus::Done, _, _))))
                        .count();
                    let has_fail = plan
                        .tasks
                        .iter()
                        .any(|t| matches!(app.orch.states.get(&t.id), Some((OrchTaskStatus::Failed(_), _, _))));
                    let col = if has_fail {
                        RED
                    } else if done == total && total > 0 {
                        GREEN
                    } else if busy {
                        BLUE
                    } else {
                        DIM
                    };
                    badge_pill(ui, &format!("{done}/{total}"), col, true);
                    if busy {
                        spinner(ui);
                    }
                } else if busy {
                    badge_pill(ui, l!("Planning…", "Планування…"), BLUE, false);
                    spinner(ui);
                } else {
                    badge_pill(ui, l!("1. Team → 2. Plan → 3. Run", "1. Команда → 2. План → 3. Запуск"), DIM, false);
                }
            });
        });

        ui.add_space(6.0);
        hairline(ui);
        ui.add_space(6.0);

        egui::ScrollArea::vertical()
            .id_salt(("orch_scroll", app.orch.view_tab))
            .min_scrolled_height(max_h)
            .max_height(max_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                if app.orch.view_tab == 0 {
                    render_mission_tab(app, ui, busy, &mut act);
                } else {
                    render_team_tab(app, ui, busy, &mut act);
                }
            });
    });

    if act.cfg_changed {
        app.save_cfg();
    }
    if act.do_plan {
        spawn_plan(app, ctx);
    }
    if act.do_run {
        start_execute(app, ctx);
    }
    if act.do_stop {
        app.orch.auto_run_after_plan = false;
        app.orch.cancel.store(true, Ordering::Relaxed);
        app.orch.status = l!("Stopping…", "Зупиняю…").into();
    }
    if act.do_clear {
        app.orch.auto_run_after_plan = false;
        app.orch.plan = None;
        app.orch.states.clear();
        app.orch.logs.clear();
        app.orch.summary = None;
        app.orch.error = None;
        app.orch.status.clear();
    }
    if let Some(s) = act.copy_summary {
        ctx.copy_text(s);
        app.toast(l!("Summary copied", "Підсумок скопійовано"));
    }
    if let Some(s) = act.send_to_chat {
        app.input = s;
        app.ui.orchestra = false;
        app.ui.focus_input = true;
        app.toast(l!("Summary sent to chat input", "Підсумок перенесено у поле чату"));
    }
    if close {
        app.ui.orchestra = false;
    }
    if act.open_model_settings {
        app.ui.orchestra = false;
        app.ui.settings = true;
        app.ui.settings_page = 1;
    }
}

fn render_mission_tab(app: &mut DamaskApp, ui: &mut egui::Ui, busy: bool, act: &mut UiActions) {
    // 1. Active Team Summary Strip
    let total_w = app.cfg.orchestra.workers.len();
    let enabled_w = app.cfg.orchestra.workers.iter().filter(|w| w.enabled).count();
    let orch_model = if !app.cfg.orchestra.orchestrator_model.trim().is_empty() {
        app.cfg.orchestra.orchestrator_model.trim().to_string()
    } else if !app.active().model.trim().is_empty() {
        app.active().model.clone()
    } else {
        l!("(session model)", "(модель сесії)").into()
    };

    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE_SOFT))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(lf!("🎯 Orchestrator: {}", "🎯 Оркестратор: {}", short(&orch_model, 28))).size(12.5).color(TX))
                        .on_hover_text(format!("{} · {}", app.cfg.orchestra.orchestrator_name, app.cfg.orchestra.orchestrator_base_url));
                    ui.label(faint("·"));
                    ui.label(dim(lf!("👷 {}/{} workers", "👷 {}/{} воркерів", enabled_w, total_w)));
                    if app.cfg.orchestra.use_worktrees {
                        ui.label(faint("·"));
                        ui.label(RichText::new(l!("🌿 Worktrees", "🌿 Worktree")).size(11.5).color(GREEN));
                    }
                    if app.cfg.orchestra.auto_verify {
                        ui.label(faint("·"));
                        ui.label(RichText::new(l!("✓ Auto-verify", "✓ Автоперевірка")).size(11.5).color(BLUE));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chip(ui, l!("⚙ Models", "⚙ Моделі"), false)
                        .on_hover_text(l!("Open Model & Provider Settings", "Відкрити налаштування моделей і провайдерів"))
                        .clicked()
                    {
                        act.open_model_settings = true;
                    }
                    if chip(ui, l!("⚙ Configure Team", "⚙ Команда"), false).clicked() {
                        app.orch.view_tab = 1;
                    }
                });
            });
        });

    ui.add_space(8.0);

    // 2. Task Goal Card
    option_card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(bold(l!("Task Goal", "Мета задачі"), 13.5));
            if app.orch.goal.trim().is_empty() && !busy {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chip(ui, l!("Bug audit & fix", "Аудит і фікс багів"), false).clicked() {
                        app.orch.goal = l!(
                            "Audit the target files for edge-case bugs, race conditions, and error handling gaps, fix all issues found, and add regression tests.",
                            "Проведи аудит цільових файлів на крайові баги, стани гонитви та прогалини в обробці помилок, виправ усі проблеми і додай регресійні тести."
                        )
                        .into();
                    }
                    if chip(ui, l!("Feature + tests", "Фіча + тести"), false).clicked() {
                        app.orch.goal = l!(
                            "Design and implement the new feature cleanly across modules, wire up configuration and UI if needed, and verify with unit and integration tests.",
                            "Спроєктуй і реалізуй нову фічу по модулях, підключи конфігурацію та UI за потреби й перевір юніт- та інтеграційними тестами."
                        )
                        .into();
                    }
                    if chip(ui, l!("Refactor module", "Рефакторинг модуля"), false).clicked() {
                        app.orch.goal = l!(
                            "Refactor the target module to remove duplication, extract clean helpers, keep public APIs intact, and verify all existing tests pass.",
                            "Відрефакторь цільовий модуль: прибери дублювання, винеси чисті хелпери, збережи публічні API і переконайся, що всі тести проходять."
                        )
                        .into();
                    }
                });
            }
        });

        egui::Frame::none()
            .fill(CODE_BG)
            .stroke(Stroke::new(1.0, LINE))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::multiline(&mut app.orch.goal)
                        .frame(false)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text(l!(
                            "Describe the engineering goal to decompose into parallel subtasks…",
                            "Опиши інженерну задачу для розбиття на паралельні підзадачі…"
                        )),
                );
            });

        ui.horizontal(|ui| {
            let has_goal = !app.orch.goal.trim().is_empty();
            if busy {
                if paint_btn(
                    ui,
                    RichText::new(l!("⏹ Stop", "⏹ Зупинити")).size(12.5),
                    RED,
                    Some(CARD2),
                    HOVER2,
                    Stroke::new(1.0, LINE),
                    8.0,
                    0.0,
                )
                .clicked()
                {
                    act.do_stop = true;
                }
                spinner(ui);
            } else if app.orch.plan.is_none() {
                ui.add_enabled_ui(has_goal, |ui| {
                    if primary(ui, l!("▶ Plan & Run", "▶ Спланувати і запустити")).clicked() {
                        app.orch.auto_run_after_plan = true;
                        act.do_plan = true;
                    }
                    if chip(ui, l!("📋 Plan only", "📋 Лише план"), false).clicked() {
                        app.orch.auto_run_after_plan = false;
                        act.do_plan = true;
                    }
                });
                if (app.orch.summary.is_some() || app.orch.error.is_some())
                    && chip(ui, l!("Clear", "Очистити"), false).clicked()
                {
                    act.do_clear = true;
                }
            } else {
                if primary(ui, l!("▶ Run Orchestra", "▶ Запустити Оркестратор")).clicked() {
                    act.do_run = true;
                }
                ui.add_enabled_ui(has_goal, |ui| {
                    if chip(ui, l!("↻ Re-plan", "↻ Перепланувати"), false).clicked() {
                        app.orch.auto_run_after_plan = false;
                        act.do_plan = true;
                    }
                });
                if chip(ui, l!("Clear", "Очистити"), false).clicked() {
                    act.do_clear = true;
                }
            }
            if !app.orch.status.is_empty() {
                ui.label(dim(&app.orch.status));
            }
        });
    });

    if let Some(err) = &app.orch.error {
        ui.add_space(8.0);
        egui::Frame::none()
            .fill(Color32::from_rgb(0x1c, 0x14, 0x19))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x2a, 0x33)))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(err).size(12.0).color(RED)).wrap());
            });
    }

    if app.orch.plan.is_none() && app.orch.error.is_none() && app.orch.summary.is_none() {
        ui.add_space(12.0);
        let cards = [
            (
                l!("1 · 🎯 Orchestrator", "1 · 🎯 Оркестратор"),
                l!(
                    "Inspects the repo and breaks your goal into a dependency-aware DAG plan.",
                    "Аналізує репозиторій і розбиває задачу на DAG-план із залежностями."
                ),
            ),
            (
                l!("2 · 👷 Parallel Waves", "2 · 👷 Паралельні хвилі"),
                l!(
                    "Runs independent workers simultaneously in isolated Git worktrees.",
                    "Запускає незалежних воркерів паралельно в ізольованих Git worktree."
                ),
            ),
            (
                l!("3 · ✅ Verify & Merge", "3 · ✅ Перевірка й злиття"),
                l!(
                    "Runs tests/builds per task, retries failures, and merges clean diffs.",
                    "Проганяє тести/збірку, повторює при збої та зливає чисті зміни."
                ),
            ),
        ];
        ui.columns(3, |cols| {
            for (ci, (col, (title, desc))) in cols.iter_mut().zip(cards).enumerate() {
                if ci < 2 {
                    col.set_max_width(col.available_width() - 5.0);
                }
                egui::Frame::none()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE_SOFT))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(14.0, 12.0))
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(78.0);
                        ui.label(bold(title, 12.5));
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(dim(desc)).wrap());
                    });
            }
        });
    }

    // 3. Live Overall Progress Bar + 4. Wave-Grouped Visual DAG
    let workers_enabled: Vec<(usize, String)> = app
        .cfg
        .orchestra
        .workers
        .iter()
        .filter(|w| w.enabled)
        .enumerate()
        .map(|(i, w)| (i, w.name.clone()))
        .collect();
    let states = &app.orch.states;
    let logs = &app.orch.logs;

    let mut removed_id: Option<String> = None;
    if let Some(plan) = app.orch.plan.as_mut() {
        ui.add_space(10.0);
        let total = plan.tasks.len();
        let mut done = 0usize;
        let mut active = 0usize;
        let mut failed = 0usize;
        for t in &plan.tasks {
            if let Some((st, _, _)) = states.get(&t.id) {
                match st {
                    OrchTaskStatus::Done => done += 1,
                    OrchTaskStatus::Running | OrchTaskStatus::Verifying | OrchTaskStatus::Retrying(_) => active += 1,
                    OrchTaskStatus::Failed(_) | OrchTaskStatus::Skipped => failed += 1,
                    OrchTaskStatus::Pending => {}
                }
            }
        }
        let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
        let pct = (frac * 100.0).round() as u32;
        let bar_col = if failed > 0 {
            RED
        } else if done == total && total > 0 {
            GREEN
        } else {
            BLUE
        };

        egui::Frame::none()
            .fill(CARD)
            .stroke(Stroke::new(1.0, LINE_SOFT))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(bold(lf!("DAG Plan ({} tasks)", "План DAG ({} задач)", total), 13.0));
                    if !plan.summary.is_empty() {
                        ui.label(faint(short(&plan.summary, 68)));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{done}/{total} · {pct}%")).size(12.0).color(bar_col));
                        if failed > 0 {
                            badge_pill(ui, &lf!("{failed} failed", "{failed} помилок"), RED, false);
                        }
                        if active > 0 {
                            badge_pill(ui, &lf!("{active} active", "{active} активних"), BLUE, false);
                        }
                    });
                });
                ui.add_space(6.0);
                bar(ui, frac, ui.available_width(), 4.0, bar_col);
            });

        let waves = compute_waves(&plan.tasks);
        let mut remove_task_idx: Option<usize> = None;
        let task_count = plan.tasks.len();

        for (wi, wave) in waves.iter().enumerate() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let kind = if wave.len() > 1 {
                    lf!("Parallel ({})", "Паралельно ({})", wave.len())
                } else {
                    l!("Single task", "Одна задача").into()
                };
                egui::Frame::none()
                    .fill(CARD2)
                    .stroke(Stroke::new(1.0, LINE))
                    .rounding(Rounding::same(99.0))
                    .inner_margin(Margin::symmetric(10.0, 3.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(lf!("Wave {} · {}", "Хвиля {} · {}", wi + 1, kind)).size(11.5).color(ACC_HI));
                    });
                ui.add_space(6.0);
                let avail = ui.available_width();
                if avail > 12.0 {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(avail, 1.0), egui::Sense::hover());
                    ui.painter().line_segment([r.left_center(), r.right_center()], Stroke::new(1.0, LINE_SOFT));
                }
            });
            ui.add_space(5.0);

            if wave.len() >= 2 && ui.available_width() >= 760.0 {
                for chunk in wave.chunks(2) {
                    if chunk.len() == 2 {
                        let (a, b) = (chunk[0], chunk[1]);
                        ui.columns(2, |cols| {
                            cols[0].set_width(cols[0].available_width() - 4.0);
                            render_task_card(&mut cols[0], a, &mut plan.tasks[a], task_count, busy, &workers_enabled, states, logs, &mut remove_task_idx);
                            cols[1].set_width(cols[1].available_width());
                            render_task_card(&mut cols[1], b, &mut plan.tasks[b], task_count, busy, &workers_enabled, states, logs, &mut remove_task_idx);
                        });
                    } else {
                        let idx = chunk[0];
                        render_task_card(ui, idx, &mut plan.tasks[idx], task_count, busy, &workers_enabled, states, logs, &mut remove_task_idx);
                    }
                    ui.add_space(4.0);
                }
            } else {
                for &idx in wave {
                    render_task_card(ui, idx, &mut plan.tasks[idx], task_count, busy, &workers_enabled, states, logs, &mut remove_task_idx);
                    ui.add_space(4.0);
                }
            }
        }

        if let Some(rm_i) = remove_task_idx {
            if plan.tasks.len() > 1 && rm_i < plan.tasks.len() {
                let removed = plan.tasks.remove(rm_i);
                for t in &mut plan.tasks {
                    t.depends_on.retain(|d| d != &removed.id);
                }
                removed_id = Some(removed.id);
            }
        }
    }
    if let Some(id) = removed_id {
        app.orch.states.remove(&id);
        app.orch.logs.remove(&id);
    }

    // 5. Final Summary Card
    if let Some(summary) = &app.orch.summary {
        ui.add_space(10.0);
        option_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold(l!("Final Summary", "Фінальний підсумок"), 13.5));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chip(ui, l!("💬 Send to Chat", "💬 В чат"), false).clicked() {
                        act.send_to_chat = Some(summary.clone());
                    }
                    if chip(ui, l!("⧉ Copy", "⧉ Копіювати"), false).clicked() {
                        act.copy_summary = Some(summary.clone());
                    }
                });
            });
            hairline(ui);
            markdown::render(ui, summary, 9_999_123);
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_task_card(
    ui: &mut egui::Ui,
    task_idx: usize,
    task: &mut OrchTask,
    task_count: usize,
    busy: bool,
    workers_enabled: &[(usize, String)],
    states: &HashMap<String, (OrchTaskStatus, String, String)>,
    logs: &HashMap<String, Vec<String>>,
    remove_task_idx: &mut Option<usize>,
) {
    let (st, worker_name, detail) = states
        .get(&task.id)
        .cloned()
        .unwrap_or_else(|| (OrchTaskStatus::Pending, String::new(), String::new()));
    let (badge, st_col) = status_badge(&st);
    let r_col = role_color(&task.role);

    let border_col = match st {
        OrchTaskStatus::Running | OrchTaskStatus::Verifying | OrchTaskStatus::Retrying(_) => BLUE,
        OrchTaskStatus::Failed(_) => RED,
        _ => LINE_SOFT,
    };

    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, border_col))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;

            // Top row: status badge, id, role pill, remove button
            ui.horizontal(|ui| {
                badge_pill(ui, &badge, st_col, false);
                ui.label(RichText::new(&task.id).monospace().size(11.5).color(FAINT));
                badge_pill(ui, &task.role, r_col, true);
                if !busy && task_count > 1 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ghost(ui, "✕", l!("Remove task", "Видалити задачу")).clicked() {
                            *remove_task_idx = Some(task_idx);
                        }
                    });
                }
            });

            // Title
            ui.add(egui::Label::new(bold(&task.title, 13.0)).wrap());

            // Worker selector / label
            if !busy && !workers_enabled.is_empty() {
                let cur_idx = task.worker_idx % workers_enabled.len();
                let cur_name = workers_enabled.get(cur_idx).map(|(_, n)| n.as_str()).unwrap_or("Worker");
                ui.horizontal(|ui| {
                    ui.label(faint(l!("👷 Worker:", "👷 Воркер:")));
                    egui::ComboBox::from_id_salt(("orch_task_wk", &task.id))
                        .selected_text(short(cur_name, 26))
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            for (idx, wname) in workers_enabled {
                                if ui.selectable_label(cur_idx == *idx, wname).clicked() {
                                    task.worker_idx = *idx;
                                }
                            }
                        });
                });
            } else {
                let assigned = if !worker_name.is_empty() {
                    worker_name
                } else if !workers_enabled.is_empty() {
                    workers_enabled[task.worker_idx % workers_enabled.len()].1.clone()
                } else {
                    l!("Default Worker", "Стандартний воркер").into()
                };
                ui.label(faint(format!("👷 {assigned}")));
            }

            // Metadata pills: deps, target files, verify_cmd
            if !task.depends_on.is_empty() || !task.target_files.is_empty() || task.verify_cmd.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                    for dep in &task.depends_on {
                        meta_pill(ui, &format!("← {dep}"), true, DIM);
                    }
                    for f in &task.target_files {
                        meta_pill(ui, &short(f, 36), true, ACC);
                    }
                    if let Some(vc) = &task.verify_cmd {
                        meta_pill(ui, &format!("✓ {}", short(vc, 44)), true, GREEN);
                    }
                });
            }

            if !detail.is_empty() && detail != task.title {
                let col = if matches!(st, OrchTaskStatus::Failed(_)) { RED } else { DIM };
                ui.add(egui::Label::new(RichText::new(short(&detail, 240)).size(11.5).color(col)).wrap());
            }

            // Collapsible Prompt drawer
            egui::CollapsingHeader::new(RichText::new(l!("Prompt", "Промпт")).size(11.5).color(DIM))
                .id_salt(("orch_prompt", &task.id))
                .default_open(false)
                .show(ui, |ui| {
                    egui::Frame::none()
                        .fill(CODE_BG)
                        .stroke(Stroke::new(1.0, LINE_SOFT))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::same(8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if !busy {
                                ui.add(
                                    egui::TextEdit::multiline(&mut task.prompt)
                                        .frame(false)
                                        .desired_rows(3)
                                        .desired_width(f32::INFINITY),
                                );
                            } else {
                                ui.add(egui::Label::new(RichText::new(&task.prompt).size(11.5).color(DIM)).selectable(true).wrap());
                            }
                        });
                });

            // Collapsible Live logs drawer
            if let Some(lines) = logs.get(&task.id) {
                if !lines.is_empty() {
                    let auto_open = matches!(
                        st,
                        OrchTaskStatus::Running | OrchTaskStatus::Verifying | OrchTaskStatus::Retrying(_) | OrchTaskStatus::Failed(_)
                    );
                    egui::CollapsingHeader::new(
                        RichText::new(lf!("Live logs ({})", "Живі логи ({})", lines.len()))
                            .size(11.5)
                            .color(if auto_open { BLUE } else { FAINT }),
                    )
                    .id_salt(("orch_log", &task.id))
                    .default_open(auto_open)
                    .show(ui, |ui| {
                        egui::Frame::none().fill(CODE_BG).rounding(Rounding::same(6.0)).inner_margin(Margin::same(6.0)).show(ui, |ui| {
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
}

fn render_team_tab(app: &mut DamaskApp, ui: &mut egui::Ui, busy: bool, act: &mut UiActions) {
    let connected = connected_providers(app);
    let all_provs = quick_providers(app);
    let presets = default_provider_presets();
    let session_url = norm_url(&app.cfg.api.base_url);
    let session_models = app.models.clone();
    if busy {
        ui.label(RichText::new(l!("⚠ Team and policy settings are locked while Orchestra is running.", "⚠ Налаштування команди та політики заблоковані під час роботи Оркестратора.")).size(12.0).color(YELLOW));
        ui.add_space(6.0);
    }

    ui.add_enabled_ui(!busy, |ui| {
        // 1. Team Templates
        option_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold(l!("Team Templates", "Швидкі шаблони команди"), 13.5));
                ui.label(faint(l!("One-click squad presets", "Готові конфігурації команди")));
            });
            ui.horizontal_wrapped(|ui| {
                if chip(ui, l!("⚡ Fast Duo", "⚡ Швидкий дует"), false).clicked() {
                    app.cfg.orchestra.workers = vec![
                        session_worker(app, "Coder".into(), "coder"),
                        session_worker(app, "Verifier".into(), "verifier"),
                    ];
                    app.orch.expanded_worker_api.clear();
                    act.cfg_changed = true;
                    app.toast(l!("Applied Fast Duo template", "Застосовано шаблон Fast Duo"));
                }
                if chip(ui, l!("🏗 Full Squad", "🏗 Повна команда"), false).clicked() {
                    app.cfg.orchestra.workers = vec![
                        session_worker(app, "Researcher".into(), "researcher"),
                        session_worker(app, "Coder 1".into(), "coder"),
                        session_worker(app, "Coder 2".into(), "coder"),
                        session_worker(app, "Verifier".into(), "verifier"),
                    ];
                    app.orch.expanded_worker_api.clear();
                    act.cfg_changed = true;
                    app.toast(l!("Applied Full Squad template", "Застосовано шаблон Full Squad"));
                }
                if chip(ui, l!("🔀 Hybrid Cloud + Local", "🔀 Гібрид Хмара + Локально"), false).clicked() {
                    let cloud = app
                        .cfg
                        .providers
                        .iter()
                        .find(|p| !p.api_key.trim().is_empty() && !is_local_url(&p.base_url))
                        .cloned()
                        .or_else(|| {
                            default_provider_presets()
                                .into_iter()
                                .find(|p| !is_local_url(&p.base_url))
                        });
                    if let Some(c) = cloud {
                        app.cfg.orchestra.orchestrator_name = c.name;
                        app.cfg.orchestra.orchestrator_base_url = c.base_url;
                        if !c.api_key.is_empty() {
                            app.cfg.orchestra.orchestrator_api_key = c.api_key;
                        }
                        if !c.model.is_empty() {
                            app.cfg.orchestra.orchestrator_model = c.model;
                        }
                        if c.ctx_tokens > 0 {
                            app.cfg.orchestra.orchestrator_ctx = c.ctx_tokens;
                        }
                    }
                    let local_model = if is_local_url(&app.cfg.api.base_url) {
                        app.active().model.clone()
                    } else {
                        String::new()
                    };
                    let mk_local = |name: &str, role: &str| OrchestraWorker {
                        name: name.into(),
                        role: role.into(),
                        base_url: "http://127.0.0.1:8080/v1".into(),
                        api_key: String::new(),
                        model: local_model.clone(),
                        ctx_tokens: 32768,
                        enabled: true,
                    };
                    app.cfg.orchestra.workers = vec![
                        mk_local("Coder (Local)", "coder"),
                        mk_local("Verifier (Local)", "verifier"),
                    ];
                    app.orch.expanded_worker_api.clear();
                    act.cfg_changed = true;
                    app.toast(l!("Applied Hybrid Cloud + Local template", "Застосовано гібридний шаблон"));
                }
            });
        });

        ui.add_space(8.0);

        // 2. Orchestrator Card
        option_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold(l!("🎯 Orchestrator (Planner & Synthesizer)", "🎯 Оркестратор (планувальник і синтезатор)"), 13.5));
                if !app.cfg.orchestra.orchestrator_name.trim().is_empty() {
                    meta_pill(ui, &short(&app.cfg.orchestra.orchestrator_name, 26), false, DIM);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chip(ui, l!("⚙ Model settings", "⚙ Налаштування моделей"), false).clicked() {
                        act.open_model_settings = true;
                    }
                    dropdown(
                        ui,
                        "orch_prov_pick",
                        RichText::new(l!("Presets", "Пресети")).size(12.0).color(TX),
                        l!("Quick-fill from built-in provider presets", "Швидко заповнити з вбудованих пресетів"),
                        |ui| {
                            for p in &presets {
                                if ui.button(&p.name).clicked() {
                                    apply_orchestrator_provider(app, p, false);
                                    act.cfg_changed = true;
                                    ui.close_menu();
                                }
                            }
                        },
                    );
                });
            });

            ui.label(faint(l!("Connected providers", "Підключені провайдери")));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                let cur_orch_url = norm_url(&app.cfg.orchestra.orchestrator_base_url);
                let any_exact_name = connected
                    .iter()
                    .any(|(x, _)| norm_url(&x.base_url) == cur_orch_url && x.name == app.cfg.orchestra.orchestrator_name);
                for (p, tag) in &connected {
                    let url_match = cur_orch_url == norm_url(&p.base_url);
                    let active = url_match && (app.cfg.orchestra.orchestrator_name == p.name || !any_exact_name);
                    let lbl = format!("{}{}", provider_tag_icon(p, tag), short(&p.name, 26));
                    let m_lbl = if p.model.is_empty() {
                        l!("session model", "модель сесії")
                    } else {
                        p.model.as_str()
                    };
                    let tip = if *tag == "nokey" {
                        lf!(
                            "{} · {}\n⚠ API key is missing — add it in Model settings",
                            "{} · {}\n⚠ API-ключ відсутній — додай у налаштуваннях моделей",
                            m_lbl,
                            p.base_url
                        )
                    } else {
                        format!("{m_lbl} · {}", p.base_url)
                    };
                    if chip(ui, lbl, active).on_hover_text(tip).clicked() {
                        apply_orchestrator_provider(app, p, true);
                        act.cfg_changed = true;
                    }
                }
            });

            if app.cfg.providers.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(dim(l!(
                        "No saved providers yet.",
                        "Збережених провайдерів ще немає."
                    )));
                    if chip(ui, l!("+ Add providers in Settings →", "+ Додати провайдери в Налаштуваннях →"), false).clicked() {
                        act.open_model_settings = true;
                    }
                });
            }

            let orch_models = model_suggestions(
                &app.cfg.orchestra.orchestrator_base_url,
                &connected,
                &all_provs,
                &session_url,
                &session_models,
            );
            if !orch_models.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                    for m in &orch_models {
                        let active = app.cfg.orchestra.orchestrator_model == *m;
                        if chip(ui, short(m, 34), active).clicked() {
                            app.cfg.orchestra.orchestrator_model = m.clone();
                            act.cfg_changed = true;
                        }
                    }
                });
            }

            ui.horizontal(|ui| {
                ui.label(dim(l!("Model", "Модель")));
                let w = (ui.available_width() - 10.0).max(220.0);
                act.cfg_changed |= styled_input(
                    ui,
                    &mut app.cfg.orchestra.orchestrator_model,
                    l!("empty = session model", "порожньо = модель сесії"),
                    w,
                    false,
                )
                .changed();
            });

            egui::CollapsingHeader::new(RichText::new(l!("⚙ Connection (Base URL & API Key)", "⚙ Підключення (Base URL та API-ключ)")).size(12.0).color(DIM))
                .id_salt("orch_conn_drawer")
                .default_open(false)
                .show(ui, |ui| {
                    egui::Grid::new("orch_conn_grid").num_columns(2).spacing(Vec2::new(10.0, 8.0)).show(ui, |ui| {
                        ui.label(dim("Base URL"));
                        act.cfg_changed |= styled_input(ui, &mut app.cfg.orchestra.orchestrator_base_url, "https://.../v1", 380.0, false).changed();
                        ui.end_row();
                        ui.label(dim(l!("API Key", "API-ключ")));
                        act.cfg_changed |= styled_input(ui, &mut app.cfg.orchestra.orchestrator_api_key, l!("optional", "необов'язково"), 380.0, true).changed();
                        ui.end_row();
                    });
                });
        });

        ui.add_space(8.0);

        // 3. Workers Roster
        let enabled_n = app.cfg.orchestra.workers.iter().filter(|w| w.enabled).count();
        let total_n = app.cfg.orchestra.workers.len();
        ui.horizontal(|ui| {
            ui.label(bold(lf!("👷 Workers ({}/{})", "👷 Воркери ({}/{})", enabled_n, total_n), 13.5));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                dropdown(
                    ui,
                    "orch_add_wk",
                    RichText::new(l!("+ From Provider", "+ З провайдера")).size(12.0).color(TX),
                    "",
                    |ui| {
                        let push_worker = |app: &mut DamaskApp, p: &ProviderProfile| {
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
                        };
                        ui.label(faint(l!("Connected providers", "Підключені провайдери")));
                        for (p, tag) in &connected {
                            let lbl = format!("{}{}", provider_tag_icon(p, tag), &p.name);
                            if ui.button(lbl).clicked() {
                                push_worker(app, p);
                                act.cfg_changed = true;
                                ui.close_menu();
                            }
                        }
                        hairline(ui);
                        ui.label(faint(l!("Presets", "Пресети")));
                        for p in &presets {
                            if ui.button(&p.name).clicked() {
                                push_worker(app, p);
                                act.cfg_changed = true;
                                ui.close_menu();
                            }
                        }
                        hairline(ui);
                        if ui.button(l!("⚙ Model settings…", "⚙ Налаштування моделей…")).clicked() {
                            act.open_model_settings = true;
                            ui.close_menu();
                        }
                    },
                );
                for (lbl, role, prefix) in [
                    (l!("+ Reviewer", "+ Рев'юер"), "reviewer", "Reviewer"),
                    (l!("+ Verifier", "+ Верифікатор"), "verifier", "Verifier"),
                    (l!("+ Researcher", "+ Дослідник"), "researcher", "Researcher"),
                    (l!("+ Coder", "+ Кодер"), "coder", "Coder"),
                ] {
                    if chip(ui, lbl, false).clicked() {
                        let idx = app.cfg.orchestra.workers.len() + 1;
                        app.cfg.orchestra.workers.push(session_worker(app, format!("{prefix} {idx}"), role));
                        act.cfg_changed = true;
                    }
                }
            });
        });

        ui.add_space(6.0);

        if app.cfg.orchestra.workers.is_empty() {
            option_card(ui, |ui| {
                ui.label(dim(l!(
                    "No custom workers yet — the active session API will be used as a default worker, or pick a template above.",
                    "Кастомних воркерів ще немає — буде використано активне API сесії або обери шаблон вище."
                )));
            });
        } else {
            let mut rm_worker: Option<usize> = None;
            for (wi, wk) in app.cfg.orchestra.workers.iter_mut().enumerate() {
                egui::Frame::none()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE_SOFT))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(14.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;

                        ui.horizontal(|ui| {
                            act.cfg_changed |= toggle_switch(ui, &mut wk.enabled).changed();
                            act.cfg_changed |= styled_input(ui, &mut wk.name, l!("name", "ім'я"), 125.0, false).changed();
                            let r_col = role_color(&wk.role);
                            egui::ComboBox::from_id_salt(("orch_role", wi))
                                .selected_text(RichText::new(&wk.role).color(r_col))
                                .width(95.0)
                                .show_ui(ui, |ui| {
                                    for r in ROLES {
                                        if ui.selectable_label(wk.role == r, RichText::new(r).color(role_color(r))).clicked() {
                                            wk.role = r.to_string();
                                            act.cfg_changed = true;
                                        }
                                    }
                                });
                            act.cfg_changed |= styled_input(ui, &mut wk.model, l!("model (optional)", "модель (опц.)"), 220.0, false).changed();

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon(ui, "🗑", l!("Remove worker", "Видалити воркера")).clicked() {
                                    rm_worker = Some(wi);
                                }
                                let api_open = app.orch.expanded_worker_api.contains(&wi);
                                if chip(ui, "⚙ API", api_open).clicked() {
                                    if api_open {
                                        app.orch.expanded_worker_api.remove(&wi);
                                    } else {
                                        app.orch.expanded_worker_api.insert(wi);
                                    }
                                }
                                let prov_lbl = format!("🔌 {}", short_host(&wk.base_url));
                                dropdown(
                                    ui,
                                    ("wk_prov_pick", wi),
                                    RichText::new(prov_lbl).size(11.5).color(DIM),
                                    l!("Switch worker provider", "Перемкнути провайдера воркера"),
                                    |ui| {
                                        for (p, tag) in &connected {
                                            let lbl = format!("{}{}", provider_tag_icon(p, tag), &p.name);
                                            if ui.button(lbl).clicked() {
                                                let url_changed = norm_url(&wk.base_url) != norm_url(&p.base_url);
                                                wk.base_url = p.base_url.clone();
                                                if !p.api_key.is_empty() || is_local_url(&p.base_url) || url_changed {
                                                    wk.api_key = p.api_key.clone();
                                                }
                                                if !p.model.is_empty() {
                                                    wk.model = p.model.clone();
                                                }
                                                if p.ctx_tokens > 0 {
                                                    wk.ctx_tokens = p.ctx_tokens;
                                                }
                                                act.cfg_changed = true;
                                                ui.close_menu();
                                            }
                                        }
                                        hairline(ui);
                                        if ui.button(l!("⚙ Model settings…", "⚙ Налаштування моделей…")).clicked() {
                                            act.open_model_settings = true;
                                            ui.close_menu();
                                        }
                                    },
                                );
                            });
                        });

                        let wk_models = model_suggestions(
                            &wk.base_url,
                            &connected,
                            &all_provs,
                            &session_url,
                            &session_models,
                        );
                        if !wk_models.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                for m in &wk_models {
                                    let active = wk.model == *m;
                                    if chip(ui, short(m, 30), active).clicked() {
                                        wk.model = m.clone();
                                        act.cfg_changed = true;
                                    }
                                }
                            });
                        }

                        if app.orch.expanded_worker_api.contains(&wi) {
                            hairline(ui);
                            ui.horizontal(|ui| {
                                ui.label(faint("Base URL"));
                                act.cfg_changed |= styled_input(ui, &mut wk.base_url, "http://.../v1", 250.0, false).changed();
                                ui.label(faint(l!("Key", "Ключ")));
                                act.cfg_changed |= styled_input(ui, &mut wk.api_key, l!("optional", "необов'язково"), 180.0, true).changed();
                            });
                        }
                    });
                ui.add_space(4.0);
            }

            if let Some(wi) = rm_worker {
                app.cfg.orchestra.workers.remove(wi);
                app.orch.expanded_worker_api.remove(&wi);
                app.orch.expanded_worker_api = app
                    .orch
                    .expanded_worker_api
                    .iter()
                    .map(|&idx| if idx > wi { idx - 1 } else { idx })
                    .collect();
                act.cfg_changed = true;
            }
        }

        ui.add_space(8.0);

        // 4. Execution Policy Card
        option_card(ui, |ui| {
            ui.label(bold(l!("Execution Policy", "Політика виконання"), 13.5));
            act.cfg_changed |= setting_toggle_row(
                ui,
                l!("Git Worktree isolation", "Ізоляція Git Worktree"),
                l!(
                    "Runs concurrent write workers in isolated git worktrees and merges clean diffs back",
                    "Запускає паралельних воркерів запису в ізольованих git worktree і зливає чисті зміни назад"
                ),
                &mut app.cfg.orchestra.use_worktrees,
            );
            hairline(ui);
            act.cfg_changed |= setting_toggle_row(
                ui,
                l!("Auto-verify (verify_cmd)", "Автоперевірка (verify_cmd)"),
                l!(
                    "Runs each task's verification command and retries on failure",
                    "Запускає команду перевірки кожної задачі та повторює при помилці"
                ),
                &mut app.cfg.orchestra.auto_verify,
            );
            hairline(ui);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(l!("Max retries per task", "Макс. повторів на задачу")).size(13.0).color(TX));
                    ui.label(faint(l!(
                        "Automatic retry attempts when verification or worker fails",
                        "Кількість автоматичних повторів при збої перевірки або воркера"
                    )));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    act.cfg_changed |= ui.add(egui::DragValue::new(&mut app.cfg.orchestra.max_retries).range(0..=4)).changed();
                });
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::compute_waves;
    use crate::orchestra::OrchTask;

    fn task(id: &str, deps: &[&str]) -> OrchTask {
        OrchTask {
            id: id.into(),
            title: id.into(),
            role: "coder".into(),
            worker_idx: 0,
            depends_on: deps.iter().map(|s| (*s).into()).collect(),
            target_files: Vec::new(),
            prompt: String::new(),
            verify_cmd: None,
        }
    }

    #[test]
    fn compute_waves_groups_diamond_dag() {
        let tasks = vec![
            task("t1", &[]),
            task("t2", &["t1"]),
            task("t3", &["t1"]),
            task("t4", &["t2", "t3"]),
        ];
        let waves = compute_waves(&tasks);
        assert_eq!(waves, vec![vec![0], vec![1, 2], vec![3]]);
    }

    #[test]
    fn compute_waves_ignores_unknown_and_self_deps() {
        let tasks = vec![task("a", &["a", "ghost"]), task("b", &["a"]), task("c", &[])];
        assert_eq!(compute_waves(&tasks), vec![vec![0, 2], vec![1]]);
        assert!(compute_waves(&[]).is_empty());
    }

    #[test]
    fn compute_waves_terminates_on_cycles() {
        // Plans are validated against cycles, but the UI must never hang or panic if one slips through.
        let tasks = vec![task("a", &["b"]), task("b", &["a"])];
        let waves = compute_waves(&tasks);
        assert_eq!(waves.iter().map(Vec::len).sum::<usize>(), 2);
    }

    /// The UI preview must match the order in which the engine actually schedules waves.
    #[test]
    fn compute_waves_matches_engine_scheduler() {
        use crate::orchestra::next_ready_wave;
        use std::collections::HashSet;
        let tasks = vec![
            task("lint", &[]),
            task("api", &[]),
            task("db", &["api"]),
            task("ui", &["api", "lint"]),
            task("e2e", &["ui", "db"]),
            task("docs", &["api"]),
        ];
        let (mut done, failed, mut started) = (HashSet::new(), HashSet::new(), HashSet::new());
        let mut engine = Vec::new();
        loop {
            let wave = next_ready_wave(&tasks, &done, &failed, &started);
            if wave.is_empty() {
                break;
            }
            for &i in &wave {
                started.insert(tasks[i].id.clone());
                done.insert(tasks[i].id.clone());
            }
            engine.push(wave);
        }
        assert_eq!(compute_waves(&tasks), engine);
    }
}
