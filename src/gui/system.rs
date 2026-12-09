//! Вкладка «Система»: моніторинг ПК (CPU/RAM/GPU/VRAM/диск, процеси на GPU)
//! і панель локальних моделей (Damask Engine, PolyStrata, Bonsai, Ollama, Strata).
use super::panels::short;
use super::theme::*;
use super::DamaskApp;
use crate::config::BackendKind;
use crate::sysmon::gib;
use eframe::egui::{self, Align, Layout, Margin, RichText, Rounding, Stroke};

/// Поріг «GPU зайнятий» — як у guard-gpu.ps1.
pub const GPU_BUSY_PCT: f32 = 30.0;

pub fn show(app: &mut DamaskApp, ui: &mut egui::Ui) {
    monitor(app, ui);
    ui.add_space(14.0);
    models(app, ui);
}

/// Компактний рядок метрики: назва · значення, тонка смуга; історія — за наведенням.
fn metric(ui: &mut egui::Ui, label: &str, value: String, pct: f32, hist: Option<Vec<f32>>) {
    let r = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(12.0).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(value).size(12.0).color(load_color(pct)));
            });
        });
        let w = ui.available_width();
        bar(ui, pct / 100.0, w, 3.0, load_color(pct));
    });
    if let Some(h) = hist.filter(|h| h.len() > 1) {
        r.response.on_hover_ui(|ui| {
            ui.label(faint(l!("last ~2 min", "останні ~2 хв")));
            sparkline(ui, &h, 220.0, 40.0, load_color(pct));
        });
    }
    ui.add_space(6.0);
}

fn monitor(app: &mut DamaskApp, ui: &mut egui::Ui) {
    let s = app.monitor.snap.lock().map(|s| s.clone()).unwrap_or_default();
    ui.label(faint(l!("PC MONITORING", "МОНІТОРИНГ ПК")));
    let hist = |k: usize| -> Vec<f32> { s.hist.iter().map(|h| [h.0, h.1, h.2][k]).collect() };
    if let Some(g) = &s.gpu {
        ui.label(dim(lf!("{} · {}°C · {:.0} W", "{} · {}°C · {:.0} Вт", g.name, g.temp, g.power_w)));
        metric(ui, "GPU", format!("{}%", g.util), g.util as f32, Some(hist(1)));
        metric(ui, "VRAM", format!("{:.1} / {:.1} GB", gib(g.vram_used), gib(g.vram_total)), g.vram_pct(), Some(hist(2)));
    } else {
        ui.label(faint(l!("No NVIDIA GPU found (nvml.dll) — showing CPU/RAM only.", "NVIDIA GPU не знайдено (nvml.dll) — показую лише CPU/RAM.")));
    }
    metric(ui, "CPU", format!("{:.0}%", s.cpu), s.cpu, Some(hist(0)));
    metric(ui, "RAM", format!("{:.1} / {:.0} GB", gib(s.ram_used), gib(s.ram_total)), s.ram_pct(), None);
    if let Some((free, total)) = s.disk {
        let used = 100.0 - free as f32 * 100.0 / total.max(1) as f32;
        let drive: String = app.project.cwd.display().to_string().chars().take(2).collect();
        metric(ui, &lf!("Disk {drive}", "Диск {drive}"), lf!("{:.0} GB free", "вільно {:.0} GB", gib(free)), used, None);
    }
    if !s.gpu_procs.is_empty() {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new(lf!("GPU processes ({})", "Процеси на GPU ({})", s.gpu_procs.len())).size(12.0).color(DIM)).id_salt("gpu_procs").show(ui, |ui| {
            for (name, used) in &s.gpu_procs {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(short(name, 30)).size(12.0).color(TX));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if *used > 0 {
                            ui.label(faint(format!("{:.2} GB", gib(*used))));
                        }
                    });
                });
            }
            ui.label(faint(l!("WDDM does not report VRAM per process — this shows who holds the GPU.", "WDDM не віддає VRAM по процесах — показано, хто тримає GPU.")));
        });
    }
}

fn models(app: &mut DamaskApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(faint(l!("LOCAL MODELS", "ЛОКАЛЬНІ МОДЕЛІ")));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if chip(ui, l!("⬇ Models", "⬇ Моделі"), false).on_hover_text(l!("Install Damask Engine and download Qwen4", "Встановити Damask Engine і завантажити Qwen4")).clicked() {
                super::model_manager::open(app);
            }
            if icon(ui, "⟳", l!("Refresh status", "Оновити статус")).clicked() {
                app.refresh_backends(true);
            }
        });
    });
    let gpu_pct = app.monitor.snap.lock().ok().and_then(|s| s.gpu.as_ref().map(|g| g.vram_pct())).unwrap_or(0.0);
    let api = app.cfg.api.base_url.trim_end_matches('/').to_string();
    if app.ui.backend_preset.len() != app.cfg.backends.len() {
        app.ui.backend_preset.resize(app.cfg.backends.len(), 0);
    }
    for i in 0..app.cfg.backends.len() {
        let b = app.cfg.backends[i].clone();
        let st = app.backends.get(i).cloned().unwrap_or_default();
        let in_use = b.kind != BackendKind::App && api == b.api_base() && st.online;
        let stroke = if in_use && st.online { GREEN } else { LINE_SOFT };
        egui::Frame::none()
            .fill(CARD)
            .stroke(Stroke::new(if in_use { 1.5 } else { 1.0 }, stroke))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::symmetric(14.0, 12.0))
            .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if b.kind != BackendKind::App {
                    led(ui, st.online);
                } else {
                    ui.label("🖥");
                }
                ui.label(bold(&b.name, 13.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if in_use {
                        ui.label(RichText::new(l!("in sessions", "у сесіях")).size(10.5).color(GREEN));
                    } else if !b.url.is_empty() {
                        ui.label(faint(b.url.trim_start_matches("http://127.0.0.1")));
                    }
                });
            });
            if !st.detail.is_empty() {
                ui.label(dim(short(&st.detail, 48)));
            }
            for (m, vram) in &st.loaded {
                let v = if *vram > 0 { format!(" · {:.1} GB VRAM", gib(*vram)) } else { String::new() };
                ui.label(RichText::new(format!("▸ {}{v}", short(m, 40))).size(11.5).color(GREEN));
            }
            // пресет
            let mut preset_key: Option<String> = None;
            let mut preset_ctx = 0;
            if !b.presets.is_empty() {
                ui.add_space(2.0);
                let sel = app.ui.backend_preset[i].min(b.presets.len() - 1);
                egui::ComboBox::from_id_salt(("preset", i)).width(ui.available_width()).selected_text(RichText::new(&b.presets[sel].label).size(12.0)).show_ui(ui, |ui| {
                    for (k, p) in b.presets.iter().enumerate() {
                        if ui.selectable_label(k == sel, &p.label).clicked() {
                            app.ui.backend_preset[i] = k;
                        }
                    }
                });
                preset_key = Some(b.presets[sel].key.clone());
                preset_ctx = b.presets[sel].ctx;
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                match b.kind {
                    BackendKind::App => {
                        if chip(ui, l!("▶ Open", "▶ Відкрити"), false).clicked() {
                            let bb = b.clone();
                            app.bg(move || crate::backends::start(&bb, None, false).map(|_| lf!("{}: starting", "{}: запускаю", bb.name)));
                        }
                    }
                    _ => {
                        if !st.online || b.kind == BackendKind::OpenAi {
                            let label = if st.online { l!("↻ Restart", "↻ Перезапуск") } else { l!("▶ Start", "▶ Старт") };
                            if chip(ui, RichText::new(label).color(GREEN), false).on_hover_text(crate::backends::start_command(&b, preset_key.as_deref(), false)).clicked() {
                                if gpu_pct > GPU_BUSY_PCT && !st.online {
                                    app.ui.confirm_start = Some((i, preset_key.clone()));
                                } else {
                                    let bb = b.clone();
                                    let pk = preset_key.clone();
                                    app.bg(move || crate::backends::start(&bb, pk.as_deref(), false).map(|_| lf!("{}: started in a new console window", "{}: старт у новому вікні консолі", bb.name)));
                                }
                            }
                        }
                        if st.online && (b.kind == BackendKind::Ollama || !b.stop.is_empty()) {
                            let label = if b.kind == BackendKind::Ollama { l!("⏏ Unload all", "⏏ Вивантажити все") } else { l!("■ Stop", "■ Стоп") };
                            if chip(ui, RichText::new(label).color(RED), false).clicked() {
                                let bb = b.clone();
                                app.bg(move || crate::backends::stop(&bb));
                            }
                        }
                        if st.online && !in_use && chip(ui, l!("⇄ Connect", "⇄ Підключити"), false).on_hover_text(l!("Make this server the harness API (address, model, context window)", "Зробити цей сервер API харнесу (адреса, модель, вікно контексту)")).clicked() {
                            use_backend(app, i, &st, preset_ctx);
                        }
                    }
                }
            });
            if b.kind == BackendKind::Ollama && st.online && !st.models.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let cur = if app.ui.ollama_pick.is_empty() { st.models[0].clone() } else { app.ui.ollama_pick.clone() };
                    egui::ComboBox::from_id_salt("ollama_pick").width(ui.available_width() - 90.0).selected_text(RichText::new(short(&cur, 26)).size(12.0)).show_ui(ui, |ui| {
                        for m in &st.models {
                            if ui.selectable_label(*m == cur, m).clicked() {
                                app.ui.ollama_pick = m.clone();
                            }
                        }
                    });
                    if chip(ui, l!("⬆ Load", "⬆ Завантажити"), false).clicked() {
                        let bb = b.clone();
                        app.bg(move || crate::backends::ollama_load(&bb, &cur));
                    }
                });
            }
        });
        ui.add_space(8.0);
    }
    ui.label(faint(l!("Damask Engine and PolyStrata share port 8080 — only one of them runs at a time. Commands and presets are edited in Settings.", "Damask Engine і PolyStrata ділять порт 8080 — працює один із них. Команди та пресети редагуються в налаштуваннях.")));
}

/// Підключити харнес до бекенда: адреса API, модель, вікно контексту з пресета.
pub fn use_backend(app: &mut DamaskApp, i: usize, st: &crate::backends::BackendStatus, preset_ctx: u32) {
    let b = &app.cfg.backends[i];
    app.cfg.api.base_url = b.api_base();
    let model = st.loaded.first().map(|m| m.0.clone()).or_else(|| st.models.first().cloned());
    if preset_ctx > 0 {
        app.cfg.api.ctx_tokens = preset_ctx;
    }
    let name = b.name.clone();
    if let Some(m) = &model {
        app.active_mut().model = m.clone();
    }
    app.save_cfg();
    app.fetch_models();
    app.toast(lf!("Connected: {name}{}", "Підключено: {name}{}", model.map(|m| format!(" · {}", short(&m, 30))).unwrap_or_default()));
}
