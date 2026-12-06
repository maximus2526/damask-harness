//! Тема: палітра, системні шрифти (Segoe UI / Consolas), спільні віджети.
use eframe::egui::{self, Color32, FontFamily, FontId, Margin, RichText, Rounding, Stroke, TextStyle, Vec2};

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x10, 0x14);
pub const SIDE: Color32 = Color32::from_rgb(0x12, 0x15, 0x1b);
pub const CARD: Color32 = Color32::from_rgb(0x18, 0x1c, 0x24);
pub const CARD2: Color32 = Color32::from_rgb(0x1e, 0x23, 0x30);
pub const CODE_BG: Color32 = Color32::from_rgb(0x0b, 0x0e, 0x13);
pub const USER_BG: Color32 = Color32::from_rgb(0x22, 0x2e, 0x45);
pub const LINE: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
pub const LINE_SOFT: Color32 = Color32::from_rgb(0x1f, 0x24, 0x2e);
pub const TX: Color32 = Color32::from_rgb(0xe6, 0xe9, 0xef);
pub const DIM: Color32 = Color32::from_rgb(0x8b, 0x93, 0xa7);
pub const FAINT: Color32 = Color32::from_rgb(0x5b, 0x62, 0x74);
pub const ACC: Color32 = Color32::from_rgb(0xe8, 0x82, 0x5a);
pub const BLUE: Color32 = Color32::from_rgb(0x6e, 0xa8, 0xfe);
pub const GREEN: Color32 = Color32::from_rgb(0x7f, 0xd8, 0x8f);
pub const RED: Color32 = Color32::from_rgb(0xf2, 0x70, 0x8a);
pub const YELLOW: Color32 = Color32::from_rgb(0xe5, 0xc0, 0x7b);

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Підключити системні шрифти Windows (не вбудовуються в exe — менший розмір).
pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var("WINDIR").map(|w| format!("{w}\\Fonts")).unwrap_or_else(|_| "C:\\Windows\\Fonts".into());
    let load = |f: &str| std::fs::read(format!("{dir}\\{f}")).ok();
    let defaults_prop = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let defaults_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let mut prop = defaults_prop.clone();
    let mut bold = defaults_prop.clone();
    let mut mono = defaults_mono.clone();
    if let Some(b) = load("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), egui::FontData::from_owned(b));
        prop.insert(0, "segoe".into());
        bold.insert(0, "segoe".into());
    }
    if let Some(b) = load("seguisb.ttf").or_else(|| load("segoeuib.ttf")) {
        fonts.font_data.insert("segoe-sb".into(), egui::FontData::from_owned(b));
        bold.insert(0, "segoe-sb".into());
    }
    if let Some(b) = load("consola.ttf").or_else(|| load("CascadiaMono.ttf")) {
        fonts.font_data.insert("mono".into(), egui::FontData::from_owned(b));
        mono.insert(0, "mono".into());
    }
    if let Some(b) = load("seguisym.ttf") {
        fonts.font_data.insert("symbols".into(), egui::FontData::from_owned(b));
        prop.push("symbols".into());
        bold.push("symbols".into());
        mono.push("symbols".into());
    }
    fonts.families.insert(FontFamily::Proportional, prop);
    fonts.families.insert(FontFamily::Monospace, mono);
    fonts.families.insert(bold_family(), bold);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(18.0, bold_family())),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating = true;
    style.animation_time = 0.12;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    // без мигання курсора: інакше простій = ~8 кадрів/с
    v.text_cursor.blink = false;
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.window_stroke = Stroke::new(1.0, LINE);
    v.window_rounding = Rounding::same(14.0);
    v.menu_rounding = Rounding::same(10.0);
    v.extreme_bg_color = CARD;
    v.faint_bg_color = CARD2;
    v.code_bg_color = CODE_BG;
    v.hyperlink_color = BLUE;
    v.selection.bg_fill = ACC.linear_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, ACC);
    v.window_shadow = egui::epaint::Shadow { offset: Vec2::new(0.0, 12.0), blur: 40.0, spread: 0.0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = egui::epaint::Shadow { offset: Vec2::new(0.0, 8.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(120) };
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = CARD;
    w.noninteractive.weak_bg_fill = CARD;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TX);
    w.noninteractive.rounding = Rounding::same(8.0);
    for (st, fill, stroke, fg) in [
        (&mut w.inactive, CARD2, LINE, DIM),
        (&mut w.hovered, HOVER2, LINE, TX),
        (&mut w.active, HOVER2, LINE, TX),
        (&mut w.open, CARD2, LINE, TX),
    ] {
        st.bg_fill = fill;
        st.weak_bg_fill = fill;
        st.bg_stroke = Stroke::new(1.0, stroke);
        st.fg_stroke = Stroke::new(1.0, fg);
        st.rounding = Rounding::same(8.0);
        st.expansion = 0.0;
    }
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size.y = BTN_H;
    ctx.set_style(style);
}

pub fn card(fill: Color32) -> egui::Frame {
    egui::Frame::none().fill(fill).stroke(Stroke::new(1.0, LINE)).rounding(Rounding::same(12.0)).inner_margin(Margin::symmetric(14.0, 10.0))
}

pub fn bold(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).family(bold_family()).size(size).color(TX)
}

pub fn dim(s: impl Into<String>) -> RichText {
    RichText::new(s).color(DIM).size(12.0)
}

pub fn faint(s: impl Into<String>) -> RichText {
    RichText::new(s).color(FAINT).size(11.0)
}

pub const HOVER: Color32 = Color32::from_rgb(0x23, 0x29, 0x35);
pub const HOVER2: Color32 = Color32::from_rgb(0x2a, 0x31, 0x3f);
pub const ACC_HI: Color32 = Color32::from_rgb(0xf0, 0x95, 0x70);
/// Стандартна висота всіх кнопок — ховер ніколи не змінює розмір.
pub const BTN_H: f32 = 28.0;

/// Єдиний рендер кнопок: фіксована висота, однакові відступи, м'який ховер без обводки.
#[allow(clippy::too_many_arguments)]
pub fn paint_btn(ui: &mut egui::Ui, text: RichText, fallback: Color32, fill: Option<Color32>, hover: Color32, stroke: Stroke, radius: f32, min_w: f32) -> egui::Response {
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let size = Vec2::new((galley.size().x + 20.0).max(min_w).max(BTN_H), BTN_H);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let bg = if enabled && (resp.hovered() || resp.has_focus()) { Some(hover) } else { fill };
        if let Some(bg) = bg {
            ui.painter().rect(rect, radius, bg, stroke);
        } else if stroke.width > 0.0 {
            ui.painter().rect_stroke(rect, radius, stroke);
        }
        let col = if enabled { fallback } else { FAINT };
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, col);
    }
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Акцентна кнопка (надіслати / запустити).
pub fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    paint_btn(ui, RichText::new(text).family(bold_family()).color(Color32::from_rgb(0x18, 0x12, 0x08)).size(13.0), TX, Some(ACC), ACC_HI, Stroke::NONE, 9.0, 0.0)
}

/// Вторинна кнопка-«чип».
pub fn chip(ui: &mut egui::Ui, text: impl Into<RichText>, active: bool) -> egui::Response {
    let rt: RichText = text.into();
    let (fill, stroke) = if active { (Color32::from_rgb(0x1a, 0x22, 0x31), Color32::from_rgb(0x2f, 0x3e, 0x5c)) } else { (CARD2, LINE) };
    paint_btn(ui, rt.size(12.5), if active { TX } else { DIM }, Some(fill), HOVER2, Stroke::new(1.0, stroke), 8.0, 0.0)
}

/// Пігулка-індикатор у топбарі.
pub fn pill(ui: &mut egui::Ui, text: impl Into<String>, color: Color32) -> egui::Response {
    paint_btn(ui, RichText::new(text).size(11.5).color(color), color, Some(CARD), HOVER, Stroke::new(1.0, LINE), 99.0, 0.0)
}

/// Плоска кнопка без фону: підсвічується лише при наведенні.
pub fn ghost(ui: &mut egui::Ui, text: impl Into<RichText>, tip: &str) -> egui::Response {
    let r = paint_btn(ui, text.into().size(12.5), DIM, None, HOVER, Stroke::NONE, 7.0, 0.0);
    if tip.is_empty() {
        r
    } else {
        r.on_hover_text(tip)
    }
}

/// Квадратна іконка-кнопка (28×28).
pub fn icon(ui: &mut egui::Ui, text: &str, tip: &str) -> egui::Response {
    ghost(ui, RichText::new(text).size(13.0).color(DIM), tip)
}

/// Кнопка, що відкриває випадне меню під собою (однаковий вигляд для всіх меню).
pub fn dropdown(ui: &mut egui::Ui, id: impl std::hash::Hash, text: impl Into<RichText>, tip: &str, body: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let resp = ghost(ui, text, tip);
    let pid = egui::Id::new(id);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(pid));
    }
    egui::popup::popup_below_widget(ui, pid, &resp, egui::popup::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(180.0);
        body(ui);
    });
    resp
}

/// Тонка смуга прогресу (зелений→жовтий).
pub fn bar(ui: &mut egui::Ui, frac: f32, width: f32, height: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(height / 2.0), CARD2);
    let mut f = rect;
    f.set_width(rect.width() * frac.clamp(0.0, 1.0));
    if f.width() > 0.5 {
        p.rect_filled(f, Rounding::same(height / 2.0), color);
    }
}

/// Колір за рівнем навантаження.
pub fn load_color(pct: f32) -> Color32 {
    if pct < 60.0 {
        GREEN
    } else if pct < 85.0 {
        YELLOW
    } else {
        RED
    }
}

/// Спарклайн (останні значення 0..100).
pub fn sparkline(ui: &mut egui::Ui, values: &[f32], width: f32, height: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(4.0), CODE_BG);
    if values.len() < 2 {
        return;
    }
    let n = values.len() as f32 - 1.0;
    let pts: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| egui::pos2(rect.left() + rect.width() * i as f32 / n, rect.bottom() - 2.0 - (rect.height() - 4.0) * v.clamp(0.0, 100.0) / 100.0))
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
}

/// Світлодіод стану.
pub fn led(ui: &mut egui::Ui, on: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
    let c = if on { GREEN } else { FAINT };
    if on {
        ui.painter().circle_filled(rect.center(), 5.0, c.linear_multiply(0.25));
    }
    ui.painter().circle_filled(rect.center(), 3.5, c);
}

pub fn fmt_tokens(t: u32) -> String {
    if t >= 1000 {
        format!("{:.1}k", t as f32 / 1000.0)
    } else {
        t.to_string()
    }
}

pub fn fmt_dur(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// Анімований індикатор: дуга, що обертається (12 px).
pub fn spinner(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    let t = ui.input(|i| i.time) as f32;
    let c = rect.center();
    let r = 5.0;
    let start = t * 6.0;
    let pts: Vec<egui::Pos2> = (0..=16).map(|k| {
        let a = start + k as f32 / 16.0 * 4.4;
        c + egui::vec2(a.cos(), a.sin()) * r
    }).collect();
    ui.painter().add(egui::Shape::line(pts, egui::Stroke::new(1.6, ACC)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
}

/// Кружечок-індикатор довільного кольору.
pub fn led_color(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, c);
}
