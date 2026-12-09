//! Вікно «Моделі»: встановлення Damask Engine і завантаження підтримуваних ним моделей Qwen4.
//! Список береться з `models.json` рушія (локально → GitHub → вбудований).
use super::theme::*;
use super::DamaskApp;
use crate::config::{Backend, BackendKind};
use crate::models::{self, Disk, Job, Manifest, ModelEntry, Source};
use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Stroke, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    pub manifest: Option<(Manifest, Source)>,
    loading: Option<mpsc::Receiver<(Manifest, Source)>>,
    pub jobs: models::Jobs,
    disk: HashMap<String, Disk>,
    scanned: Option<Instant>,
    /// id моделі, видалення якої чекає підтвердження.
    confirm_delete: Option<String>,
    engine_target: String,
    /// Щойно відкрито — прокрутити на початок.
    to_top: u8,
}

impl State {
    /// Чи йде хоч одна фонова задача (для перемальовки й попередження при виході).
    pub fn busy(&self) -> bool {
        self.jobs.values().any(|j| !j.snap().finished)
    }
}

/// Тека встановленого Damask Engine — з команди старту бекенда «Damask…».
pub fn engine_root(app: &DamaskApp) -> Option<PathBuf> {
    app.cfg
        .backends
        .iter()
        .filter(|b| b.kind == BackendKind::OpenAi && b.name.to_lowercase().contains("damask"))
        .find_map(crate::backends::script_root)
}

/// Відкрити вікно (і почати читати маніфест).
pub fn open(app: &mut DamaskApp) {
    app.ui.models = true;
    app.mm.to_top = 6;
    reload(app);
}

fn reload(app: &mut DamaskApp) {
    if app.mm.loading.is_some() {
        return;
    }
    let root = engine_root(app);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(models::load(root.as_deref()));
    });
    app.mm.loading = Some(rx);
    app.mm.scanned = None;
}

/// Прописати встановлений рушій у бекенд «Damask Engine» (старт/стоп через його скрипти).
fn register_engine(app: &mut DamaskApp, info: &models::EngineInfo, root: &std::path::Path) {
    let start = format!("\"{}\" {{preset}}", root.join(&info.start).display());
    let stop = format!("\"{}\"", root.join(&info.stop).display());
    if let Some(b) = app.cfg.backends.iter_mut().find(|b| b.kind == BackendKind::OpenAi && b.name.to_lowercase().contains("damask")) {
        b.start = start;
        b.stop = stop;
    } else {
        let mut b = crate::config::default_backends().into_iter().next().unwrap_or(Backend {
            name: info.name.clone(),
            kind: BackendKind::OpenAi,
            url: "http://127.0.0.1:8080".into(),
            start: String::new(),
            stop: String::new(),
            console: true,
            presets: Vec::new(),
        });
        b.start = start;
        b.stop = stop;
        app.cfg.backends.insert(0, b);
    }
    app.save_cfg();
}

pub fn show(app: &mut DamaskApp, ctx: &egui::Context) {
    if let Some(rx) = &app.mm.loading {
        if let Ok(m) = rx.try_recv() {
            app.mm.manifest = Some(m);
            app.mm.loading = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
    let root = engine_root(app);
    // завершені задачі: рушій — прописати в бекенди; модель — оновити статуси
    let finished: Vec<(String, models::Progress)> = app.mm.jobs.iter().map(|(k, j)| (k.clone(), j.snap())).filter(|(_, p)| p.finished).collect();
    for (id, p) in finished {
        if p.error.is_none() {
            app.mm.jobs.remove(&id);
            if id == "engine" {
                if let Some((m, _)) = app.mm.manifest.clone() {
                    let target = PathBuf::from(app.mm.engine_target.trim());
                    register_engine(app, &m.engine, &target);
                    app.toast(l!("✓ Damask Engine installed", "✓ Damask Engine встановлено"));
                    reload(app);
                }
            } else {
                app.toast(l!("✓ Model downloaded — start it in the System panel", "✓ Модель завантажено — запусти її на панелі «Система»"));
                app.refresh_backends(true);
            }
            app.mm.scanned = None;
        }
    }
    if app.mm.busy() {
        ctx.request_repaint_after(Duration::from_millis(300));
    }
    let Some((m, src)) = app.mm.manifest.clone() else {
        if super::dialogs::modal_pub(ctx, "models", l!("Models", "Моделі"), 760.0, |ui| {
            ui.horizontal(|ui| {
                spinner(ui);
                ui.label(dim(l!("Loading the list of models supported by Damask Engine…", "Читаю список моделей, які підтримує Damask Engine…")));
            });
        }) {
            app.ui.models = false;
        }
        return;
    };
    let roots = models::model_roots(&m, root.as_deref());
    let dl_root = models::download_root(&m, root.as_deref());
    if app.mm.scanned.map(|t| t.elapsed() > Duration::from_secs(3)).unwrap_or(true) {
        app.mm.disk = m.models.iter().map(|e| (e.id.clone(), models::disk_state(e, &roots))).collect();
        app.mm.scanned = Some(Instant::now());
    }
    if app.mm.engine_target.is_empty() {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
        app.mm.engine_target = format!("{home}\\Damask-Engine");
    }
    let engine_ok = root.as_deref().map(|r| models::engine_installed(&m.engine, r)).unwrap_or(false);
    let close = super::dialogs::modal_pub(ctx, "models", l!("Models", "Моделі"), 760.0, |ui| {
        // Area не дає висоти наперед — задаємо її явно, інакше прокрутка схлопується до рядка
        let h = (ctx.screen_rect().height() - 150.0).clamp(220.0, 680.0);
        let mut sa = egui::ScrollArea::vertical().id_salt("models_scroll").min_scrolled_height(h).max_height(h).auto_shrink([false, true]);
        // кілька перших кадрів: Area ще підбирає розмір і зсуває прокрутку
        if app.mm.to_top > 0 {
            app.mm.to_top -= 1;
            ctx.request_repaint();
            // фокус у полі вводу під модалкою просить прокрутку до курсора — і її підхоплює наш список
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            sa = sa.vertical_scroll_offset(0.0);
        }
        sa.show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 12.0);
            // 1. рушій
            engine_card(app, ui, &m, root.as_deref(), engine_ok);
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(bold(l!("Qwen4 for Damask Engine", "Qwen4 для Damask Engine"), 13.5));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost(ui, RichText::new("⟳").color(DIM), l!("Reload model list", "Перечитати список моделей")).clicked() {
                        reload(app);
                    }
                });
            });
            ui.label(faint(l!("Only variants the engine can run. Greyed out — already on disk.", "Лише варіанти, які рушій уміє запускати. Сірі — уже на диску.")));
            ui.add_space(6.0);
            for e in m.models.iter().filter(|e| !e.is_addon()) {
                model_row(app, ui, e, &dl_root);
            }
            ui.add_space(10.0);
            ui.label(bold(l!("Add-ons", "Додатки"), 13.0));
            ui.add_space(4.0);
            for e in m.models.iter().filter(|e| e.is_addon()) {
                model_row(app, ui, e, &dl_root);
            }
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let free = models::free_space(&dl_root).map(|f| lf!(" · {} free", " · вільно {}", models::fmt_size(f))).unwrap_or_default();
                ui.label(faint(lf!("Models folder: {}{free}", "Тека моделей: {}{free}", dl_root.display())));
                if ghost(ui, RichText::new("📁").color(DIM), l!("Open folder", "Відкрити теку")).clicked() {
                    let _ = std::fs::create_dir_all(&dl_root);
                    super::open_path(&dl_root);
                }
            });
            let src_text = match &src {
                Source::Engine(p) => lf!("List: {}", "Список: {}", p.display()),
                Source::GitHub => l!("List: models.json from GitHub (engine not installed yet)", "Список: models.json з GitHub (рушій ще не встановлено)").to_string(),
                Source::Builtin => l!("List: built-in (GitHub unavailable)", "Список: вбудований (GitHub недоступний)").to_string(),
            };
            ui.label(faint(src_text));
        });
    });
    if close {
        app.ui.models = false;
        app.mm.confirm_delete = None;
    }
}

fn engine_card(app: &mut DamaskApp, ui: &mut egui::Ui, m: &Manifest, root: Option<&std::path::Path>, installed: bool) {
    let job = app.mm.jobs.get("engine").cloned();
    egui::Frame::none()
        .fill(if installed { CARD } else { Color32::from_rgb(0x1f, 0x1a, 0x17) })
        .stroke(Stroke::new(1.0, if installed { LINE } else { Color32::from_rgb(0x5a, 0x3a, 0x2a) }))
        .rounding(12.0)
        .inner_margin(Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                mascot(ui, 30.0, if job.is_some() { Mood::Running } else if installed { Mood::Idle } else { Mood::Asking }, "");
                ui.vertical(|ui| {
                    ui.label(bold(m.engine.display_name(), 14.0));
                    ui.label(faint(l!("Qwen4-35B engine for 12 GB VRAM: 134–159 tok/s, API at 127.0.0.1:8080", "Рушій Qwen4-35B для 12 ГБ VRAM: 134–159 т/с, API на 127.0.0.1:8080")));
                });
            });
            ui.add_space(6.0);
            if let Some(j) = job {
                let p = j.snap();
                progress_line(ui, &p, &j);
                if let Some(e) = &p.error {
                    ui.label(RichText::new(e).size(12.0).color(RED));
                    if chip(ui, l!("↻ Try again", "↻ Спробувати ще раз"), false).clicked() {
                        app.mm.jobs.remove("engine");
                    }
                }
            } else if installed {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(l!("✓ Installed", "✓ Встановлено")).size(12.5).color(GREEN));
                    if let Some(r) = root {
                        ui.label(faint(r.display().to_string()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if chip(ui, l!("📁 Folder", "📁 Тека"), false).clicked() {
                                super::open_path(r);
                            }
                        });
                    }
                });
            } else {
                ui.label(dim(l!("First, install the engine: code from GitHub and a prebuilt strata-poly.exe from the release.", "Спершу встановимо рушій: код з GitHub і готовий strata-poly.exe з релізу.")));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 40.0;
                    ui.add(egui::TextEdit::singleline(&mut app.mm.engine_target).desired_width(w).hint_text(l!("Engine folder", "Тека для рушія")));
                    if ghost(ui, RichText::new("📁").color(DIM), l!("Choose folder", "Вибрати теку")).clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            app.mm.engine_target = d.join("Damask-Engine").display().to_string();
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if primary(ui, l!("⬇ Install Damask Engine", "⬇ Встановити Damask Engine")).clicked() {
                        let target = PathBuf::from(app.mm.engine_target.trim());
                        app.mm.jobs.insert("engine".into(), models::start_engine_install(&m.engine, &target));
                    }
                });
                ui.label(faint(l!("Requires Git for Windows and Python 3.11 (engine server — terminal\\serve).", "Потрібні Git for Windows і Python 3.11 (сервер рушія — terminal\\serve).")));
            }
        });
}

fn progress_line(ui: &mut egui::Ui, p: &models::Progress, j: &Job) {
    let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
    bar(ui, frac, ui.available_width(), 4.0, ACC);
    ui.horizontal(|ui| {
        let mut t = p.stage.clone();
        if p.total > 0 {
            t = lf!("{} of {}", "{} з {}", models::fmt_size(p.done), models::fmt_size(p.total));
            if p.speed > 0.0 {
                t.push_str(&lf!(" · {:.1} MB/s", " · {:.1} МБ/с", p.speed / 1_048_576.0));
                let left = (p.total.saturating_sub(p.done)) as f64 / p.speed;
                if left.is_finite() && left > 1.0 {
                    t.push_str(&lf!(" · {} left", " · ще {}", fmt_dur(left as u64)));
                }
            }
        }
        ui.label(RichText::new(t).size(11.5).color(DIM));
        if !p.finished {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ghost(ui, RichText::new(l!("✕ Cancel", "✕ Скасувати")).color(DIM), l!("Stop (what is already downloaded is kept — you can resume)", "Зупинити (вже завантажене збережеться — можна докачати)")).clicked() {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
    });
}

fn badge(ui: &mut egui::Ui, text: &str, col: Color32) {
    egui::Frame::none().fill(col.linear_multiply(0.14)).rounding(6.0).inner_margin(Margin::symmetric(6.0, 1.0)).show(ui, |ui| {
        ui.label(RichText::new(text).size(10.5).color(col));
    });
}

fn model_row(app: &mut DamaskApp, ui: &mut egui::Ui, e: &ModelEntry, dl_root: &std::path::Path) {
    let disk = app.mm.disk.get(&e.id).cloned().unwrap_or(Disk::Missing);
    let job = app.mm.jobs.get(&e.id).cloned();
    let installed = matches!(disk, Disk::Installed(_)) && job.is_none();
    let (fill, stroke) = if installed { (Color32::from_rgb(0x15, 0x17, 0x1c), LINE_SOFT) } else { (CARD, LINE) };
    egui::Frame::none().fill(fill).stroke(Stroke::new(1.0, stroke)).rounding(12.0).inner_margin(Margin::symmetric(12.0, 10.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let tx = if installed { FAINT } else { TX };
        ui.horizontal(|ui| {
            ui.label(RichText::new(e.display_name()).size(13.0).color(tx).family(bold_family()));
            if e.recommended {
                badge(ui, l!("recommended", "рекомендовано"), if installed { FAINT } else { ACC });
            }
            if e.uncensored {
                badge(ui, "uncensored", if installed { FAINT } else { RED });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(faint(models::fmt_size(e.total())));
            });
        });
        if !e.display_note().is_empty() {
            ui.label(RichText::new(e.display_note()).size(12.0).color(if installed { FAINT } else { DIM }));
        }
        ui.add_space(4.0);
        if let Some(j) = &job {
            let p = j.snap();
            progress_line(ui, &p, j);
            if let Some(err) = &p.error {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(err).size(12.0).color(if err == "скасовано" || err == "cancelled" || err == "canceled" { DIM } else { RED }));
                    if chip(ui, l!("⬇ Resume", "⬇ Докачати"), false).clicked() {
                        // у ту ж теку, куди качала задача (недокачане могло лежати не в теці за замовчуванням)
                        app.mm.jobs.insert(e.id.clone(), models::start_download(e, &j.root));
                    }
                    if ghost(ui, RichText::new(l!("Close", "Закрити")).color(DIM), "").clicked() {
                        app.mm.jobs.remove(&e.id);
                        app.mm.scanned = None;
                    }
                });
            }
            return;
        }
        ui.horizontal(|ui| match &disk {
            Disk::Installed(dir) => {
                ui.label(RichText::new(l!("✓ Downloaded", "✓ Завантажено")).size(12.0).color(FAINT)).on_hover_text(dir.display().to_string());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if app.mm.confirm_delete.as_deref() == Some(e.id.as_str()) {
                        if paint_btn(ui, RichText::new(l!("Delete", "Видалити")).size(12.5).color(TX), TX, Some(Color32::from_rgb(0x5a, 0x24, 0x30)), Color32::from_rgb(0x70, 0x2c, 0x3a), Stroke::NONE, 8.0, 0.0).clicked() {
                            match models::delete(e, dir) {
                                Ok(freed) => app.toast(lf!("🗑 Deleted · {} freed", "🗑 Видалено · звільнено {}", models::fmt_size(freed))),
                                Err(err) => app.toast(lf!("Could not delete: {err}", "Не вдалося видалити: {err}")),
                            }
                            app.mm.confirm_delete = None;
                            app.mm.scanned = None;
                        }
                        if ghost(ui, RichText::new(l!("Cancel", "Скасувати")).color(DIM), "").clicked() {
                            app.mm.confirm_delete = None;
                        }
                        ui.label(RichText::new(lf!("Permanently delete {} from disk?", "Назавжди видалити {} з диска?", models::fmt_size(e.total()))).size(12.0).color(RED));
                    } else if ghost(ui, RichText::new(l!("🗑 Delete", "🗑 Видалити")).color(DIM), &lf!("Delete model files from {}", "Видалити файли моделі з {}", dir.display())).clicked() {
                        app.mm.confirm_delete = Some(e.id.clone());
                    }
                });
            }
            Disk::Partial(dir, have) => {
                ui.label(faint(lf!("partially downloaded: {} of {}", "недокачано: {} з {}", models::fmt_size(*have), models::fmt_size(e.total()))));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, l!("⬇ Resume", "⬇ Докачати")).clicked() {
                        let root = dir.ancestors().nth(e.dir.split(['\\', '/']).count()).map(|p| p.to_path_buf()).unwrap_or_else(|| dl_root.to_path_buf());
                        app.mm.jobs.insert(e.id.clone(), models::start_download(e, &root));
                    }
                });
            }
            Disk::Missing => {
                if !e.presets.is_empty() {
                    ui.label(faint(lf!("presets: {}", "пресети: {}", e.presets.join(", "))));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let enough = models::free_space(dl_root).map(|f| f > e.total()).unwrap_or(true);
                    let r = ui.add_enabled_ui(enough, |ui| primary(ui, l!("⬇ Download", "⬇ Завантажити"))).inner;
                    if !enough {
                        r.on_disabled_hover_text(l!("Not enough disk space", "Недостатньо місця на диску"));
                    } else if r.clicked() {
                        app.mm.jobs.insert(e.id.clone(), models::start_download(e, dl_root));
                    }
                });
            }
        });
    });
    ui.add_space(6.0);
    let _ = Vec2::ZERO;
}
