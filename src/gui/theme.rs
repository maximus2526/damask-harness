//! Тема: палітра, системні шрифти (Segoe UI / Consolas), спільні віджети.
use eframe::egui::{self, Color32, FontFamily, FontId, Margin, RichText, Rounding, Stroke, TextStyle, Vec2};

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x12);
pub const SIDE: Color32 = Color32::from_rgb(0x10, 0x13, 0x1a);
pub const CARD: Color32 = Color32::from_rgb(0x16, 0x1a, 0x24);
pub const CARD2: Color32 = Color32::from_rgb(0x1d, 0x22, 0x30);
pub const CODE_BG: Color32 = Color32::from_rgb(0x09, 0x0c, 0x11);
pub const USER_BG: Color32 = Color32::from_rgb(0x1c, 0x24, 0x3b);
pub const LINE: Color32 = Color32::from_rgb(0x27, 0x2e, 0x3f);
pub const LINE_SOFT: Color32 = Color32::from_rgb(0x1e, 0x24, 0x33);
pub const LINE_HI: Color32 = Color32::from_rgb(0x3a, 0x43, 0x58);
pub const TX: Color32 = Color32::from_rgb(0xeb, 0xee, 0xf5);
pub const DIM: Color32 = Color32::from_rgb(0x93, 0x9c, 0xb2);
pub const FAINT: Color32 = Color32::from_rgb(0x60, 0x68, 0x7c);
/// Акцентний колір Damask: прохолодний платиновий графіт / Frosted Glass.
pub const ACC: Color32 = Color32::from_rgb(0xa8, 0xb8, 0xd4);
pub const ACC_STROKE: Color32 = Color32::from_rgba_premultiplied(58, 58, 58, 58);
pub const ACC_SOFT: Color32 = Color32::from_rgb(0x21, 0x27, 0x36);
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
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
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
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(168, 184, 212, 65);
    v.selection.stroke = Stroke::new(1.0, ACC_HI);
    v.window_shadow = egui::epaint::Shadow { offset: Vec2::new(0.0, 18.0), blur: 48.0, spread: 0.0, color: Color32::from_black_alpha(185) };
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
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size.y = BTN_H;
    ctx.set_style(style);
}

pub fn card(fill: Color32) -> egui::Frame {
    egui::Frame::none().fill(fill).stroke(Stroke::new(1.0, LINE)).rounding(Rounding::same(10.0)).inner_margin(Margin::symmetric(14.0, 10.0))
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

pub const HOVER: Color32 = Color32::from_rgb(0x22, 0x28, 0x37);
pub const HOVER2: Color32 = Color32::from_rgb(0x2a, 0x32, 0x45);
pub const ACC_HI: Color32 = Color32::from_rgb(0xd4, 0xde, 0xee);
/// Стандартна висота всіх кнопок — ховер ніколи не змінює розмір.
pub const BTN_H: f32 = 30.0;

/// Єдиний рендер кнопок: фіксована висота, однакові відступи, м'який ховер без обводки.
#[allow(clippy::too_many_arguments)]
/// Маленька намальована стрілка «вниз» (шрифтові ⌄/v виглядають як літера).
pub fn chevron(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    let s = 3.2;
    p.line_segment([egui::pos2(c.x - s, c.y - s * 0.5), egui::pos2(c.x, c.y + s * 0.5)], Stroke::new(1.4, color));
    p.line_segment([egui::pos2(c.x, c.y + s * 0.5), egui::pos2(c.x + s, c.y - s * 0.5)], Stroke::new(1.4, color));
}

/// Місце під стрілку праворуч у кнопці-меню.
pub fn chevron_slot(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
    chevron(ui.painter(), r.center(), color);
}

pub fn paint_btn(ui: &mut egui::Ui, text: RichText, fallback: Color32, fill: Option<Color32>, hover: Color32, stroke: Stroke, radius: f32, min_w: f32) -> egui::Response {
    paint_btn_ex(ui, text, fallback, fill, hover, stroke, radius, min_w, false)
}

#[allow(clippy::too_many_arguments)]
fn paint_btn_ex(ui: &mut egui::Ui, text: RichText, fallback: Color32, fill: Option<Color32>, hover: Color32, stroke: Stroke, radius: f32, min_w: f32, chev: bool) -> egui::Response {
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let extra = if chev { 14.0 } else { 0.0 };
    let size = Vec2::new((galley.size().x + 20.0 + extra).max(min_w).max(BTN_H), BTN_H);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hov = enabled && (resp.hovered() || resp.has_focus());
        let bg = if hov { Some(hover) } else { fill };
        let effective_stroke = if hov && stroke.color == LINE {
            Stroke::new(stroke.width, LINE_HI)
        } else {
            stroke
        };
        if let Some(bg) = bg {
            ui.painter().rect(rect, radius, bg, effective_stroke);
        } else if effective_stroke.width > 0.0 {
            ui.painter().rect_stroke(rect, radius, effective_stroke);
        }
        let col = if !enabled {
            FAINT
        } else if hov && fallback == DIM {
            TX
        } else {
            fallback
        };
        let text_pos = rect.center() - galley.size() / 2.0 - Vec2::new(extra / 2.0, 0.0);
        ui.painter().galley(text_pos, galley, col);
        if chev {
            chevron(ui.painter(), egui::pos2(rect.right() - 13.0, rect.center().y), FAINT);
        }
    }
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Головна кнопка дії у мінімалістичному темному графітовому стилі.
pub fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let fg = Color32::from_rgb(0xf4, 0xf6, 0xfa);
    let galley = egui::WidgetText::from(RichText::new(text).family(bold_family()).color(fg).size(13.0))
        .into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let h = 32.0;
    let size = Vec2::new((galley.size().x + 24.0).max(h), h);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hov = enabled && (resp.hovered() || resp.has_focus());
        let pressed = enabled && resp.is_pointer_button_down_on();
        let p = ui.painter();
        let bg = if !enabled {
            CARD2
        } else if pressed {
            Color32::from_rgb(0x21, 0x27, 0x36)
        } else if hov {
            Color32::from_rgb(0x33, 0x3c, 0x52)
        } else {
            Color32::from_rgb(0x28, 0x2f, 0x40)
        };
        let border = if !enabled {
            LINE
        } else if hov {
            Color32::from_rgb(0x54, 0x60, 0x7e)
        } else {
            Color32::from_rgb(0x3f, 0x48, 0x60)
        };
        p.rect(rect, 8.0, bg, Stroke::new(1.0, border));
        let shift = if pressed { Vec2::new(0.0, 0.5) } else { Vec2::ZERO };
        let text_pos = rect.center() - galley.size() / 2.0 + shift;
        p.galley(text_pos, galley, if enabled { fg } else { FAINT });
    }
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Вторинна кнопка-«чип» у мінімалістичному темному стилі.
pub fn chip(ui: &mut egui::Ui, text: impl Into<RichText>, active: bool) -> egui::Response {
    let rt: RichText = text.into();
    let (fill, stroke, col) = if active {
        (Color32::from_rgb(0x22, 0x28, 0x38), Color32::from_rgb(0x46, 0x52, 0x6e), TX)
    } else {
        (CARD, LINE, DIM)
    };
    paint_btn(ui, rt.size(12.5), col, Some(fill), HOVER, Stroke::new(1.0, stroke), 8.0, 0.0)
}

/// Пігулка клавіатурного скорочення (сучасний keycap badge).
pub fn kbd_badge(ui: &mut egui::Ui, key: &str) {
    egui::Frame::none()
        .fill(CODE_BG)
        .stroke(Stroke::new(1.0, LINE))
        .rounding(Rounding::same(6.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(key).monospace().size(11.5).color(TX));
        });
}

/// Згрупована картка для налаштувань та опцій із комфортними відступами.
pub fn option_card(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE_SOFT))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(18.0, 14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            body(ui);
        });
}

/// Компактний перемикач (pill toggle switch).
pub fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let (track_fill, track_border) = if *on {
            (Color32::from_rgb(0x23, 0x4a, 0x3b), Color32::from_rgb(0x3f, 0x8f, 0x6c))
        } else {
            (Color32::from_rgb(0x1f, 0x25, 0x34), if hovered { LINE_HI } else { LINE })
        };
        ui.painter().rect(rect, 10.0, track_fill, Stroke::new(1.0, track_border));

        let knob_x = if *on { rect.right() - 10.0 } else { rect.left() + 10.0 };
        let knob_fill = if *on {
            Color32::from_rgb(0xf4, 0xf7, 0xfb)
        } else if hovered {
            TX
        } else {
            Color32::from_rgb(0x9a, 0xa4, 0xb8)
        };
        ui.painter().circle_filled(egui::pos2(knob_x, rect.center().y), 7.0, knob_fill);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Рядок налаштування з назвою, підзаголовком і перемикачем праворуч.
pub fn setting_toggle_row(ui: &mut egui::Ui, title: &str, subtitle: &str, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        let max_w = (ui.available_width() - 50.0).max(120.0);
        ui.vertical(|ui| {
            ui.set_max_width(max_w);
            ui.add(egui::Label::new(RichText::new(title).size(13.0).color(TX)).wrap());
            if !subtitle.is_empty() {
                ui.add_space(2.0);
                ui.add(egui::Label::new(dim(subtitle)).wrap());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if toggle_switch(ui, on).changed() {
                changed = true;
            }
        });
    });
    changed
}

/// Тонкий горизонтальний роздільник між секціями або рядками налаштувань.
pub fn hairline(ui: &mut egui::Ui) {
    ui.add_space(2.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, LINE_SOFT));
    ui.add_space(2.0);
}

/// Однорядкове поле введення в єдиному стилі (`BTN_H` висота, `CODE_BG` фон).
pub fn styled_input(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32, password: bool) -> egui::Response {
    let id = ui.next_auto_id().with("si");
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let stroke_col = if focused { LINE_HI } else { LINE };
    egui::Frame::none()
        .fill(CODE_BG)
        .stroke(Stroke::new(1.0, stroke_col))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(10.0, 0.0))
        .show(ui, |ui| {
            ui.set_height(BTN_H);
            if width.is_finite() {
                ui.set_width((width - 20.0).max(40.0));
            } else {
                ui.set_width(ui.available_width().max(40.0));
            }
            ui.horizontal_centered(|ui| {
                ui.add(
                    egui::TextEdit::singleline(text)
                        .id(id)
                        .frame(false)
                        .password(password)
                        .vertical_align(egui::Align::Center)
                        .desired_width(f32::INFINITY)
                        .hint_text(RichText::new(hint).color(FAINT)),
                )
            })
            .inner
        })
        .inner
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

/// Кнопка «⋯» без стрілки, що відкриває меню дій.
pub fn dots_menu(ui: &mut egui::Ui, id: impl std::hash::Hash, tip: &str, body: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let mut resp = paint_btn(ui, RichText::new("⋯").size(14.0), DIM, None, HOVER, Stroke::NONE, 7.0, 0.0);
    if !tip.is_empty() {
        resp = resp.on_hover_text(tip);
    }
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

/// Кнопка, що відкриває випадне меню під собою (однаковий вигляд для всіх меню).
pub fn dropdown(ui: &mut egui::Ui, id: impl std::hash::Hash, text: impl Into<RichText>, tip: &str, body: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let mut resp = paint_btn_ex(ui, text.into().size(12.5), DIM, None, HOVER, Stroke::NONE, 7.0, 0.0, true);
    if !tip.is_empty() {
        resp = resp.on_hover_text(tip);
    }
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

/// Кругла кнопка «надіслати»: намальована стрілка вгору; неактивна — приглушена.
pub fn send_button(ui: &mut egui::Ui, ready: bool) -> egui::Response {
    let d = 32.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), egui::Sense::click());
    let p = ui.painter();
    let c = rect.center();
    let hov = resp.hovered();
    let (fill, border, fg) = if ready {
        (
            if hov { Color32::from_rgb(0x39, 0x43, 0x5c) } else { Color32::from_rgb(0x2d, 0x35, 0x48) },
            Color32::from_rgb(0x48, 0x54, 0x70),
            Color32::WHITE,
        )
    } else {
        (if hov { HOVER2 } else { CARD2 }, LINE_SOFT, FAINT)
    };
    p.circle_filled(c, d / 2.0, fill);
    p.circle_stroke(c, d / 2.0 - 0.5, Stroke::new(1.0, border));
    let st = Stroke::new(1.8, fg);
    p.line_segment([egui::pos2(c.x, c.y + 5.5), egui::pos2(c.x, c.y - 5.5)], st);
    p.line_segment([egui::pos2(c.x - 4.5, c.y - 1.0), egui::pos2(c.x, c.y - 5.5)], st);
    p.line_segment([egui::pos2(c.x + 4.5, c.y - 1.0), egui::pos2(c.x, c.y - 5.5)], st);
    if hov && ready {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Кругла кнопка «зупинити»: квадрат усередині і тонке кільце, що обертається, поки агент працює.
pub fn stop_button(ui: &mut egui::Ui) -> egui::Response {
    let d = 34.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), egui::Sense::click());
    let p = ui.painter();
    let c = rect.center();
    let hov = resp.hovered();
    p.circle_filled(c, d / 2.0, if hov { Color32::from_rgb(0x3d, 0x22, 0x2a) } else { CARD2 });
    p.circle_stroke(c, d / 2.0 - 1.0, Stroke::new(1.5, LINE));
    let t = ui.input(|i| i.time) as f32;
    let pts: Vec<egui::Pos2> = (0..=20)
        .map(|k| {
            let a = t * 3.2 + k as f32 / 20.0 * 1.9;
            c + egui::vec2(a.cos(), a.sin()) * (d / 2.0 - 1.0)
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.8, ACC)));
    p.rect_filled(egui::Rect::from_center_size(c, Vec2::splat(10.0)), 2.5, if hov { RED } else { TX });
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    resp
}

/// Кружечок-індикатор довільного кольору.
pub fn led_color(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, c);
}

// ---------- Маскот Damask: усміхнене ковадло з живими очима ----------
// Координати — в умовній сітці 64×64; маскот займає x 9..55, y 19..52.
pub const STEEL: Color32 = Color32::from_rgb(0xcf, 0xd6, 0xe1);
pub const STEEL_SHADE: Color32 = Color32::from_rgb(0xaa, 0xb4, 0xc4);
pub const STEEL_DARK: Color32 = Color32::from_rgb(0x7d, 0x88, 0x9a);
pub const EYE: Color32 = Color32::from_rgb(0x16, 0x19, 0x20);
pub const SCLERA: Color32 = Color32::from_rgb(0xf7, 0xf9, 0xfc);
const EYES: [(f32, f32); 2] = [(25.0, 27.5), (39.0, 27.5)];
const SCLERA_R: f32 = 4.5;
const PUPIL_R: f32 = 2.5;
const MOUTH: (f32, f32) = (32.0, 36.2);

/// Настрій маскота — міняється від того, що зараз робить агент.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mood {
    /// Спокій: стежить очима за курсором, зрідка моргає.
    Idle,
    /// Задоволений: очі-дужки й широка усмішка.
    Happy,
    /// Думає: погляд угору, одна брова піднята.
    Thinking,
    /// Читає файли / шукає: очі бігають рядками.
    Reading,
    /// Пише або редагує: дивиться вниз, на роботу.
    Writing,
    /// Виконує команду: примружений рішучий погляд, іскра.
    Running,
    /// Чекає на дозвіл: великі очі, брови вгору.
    Asking,
    /// Помилка: стривожені брови, сумний рот.
    Error,
}

impl Mood {
    pub fn animated(self) -> bool {
        matches!(self, Mood::Thinking | Mood::Reading | Mood::Writing | Mood::Running | Mood::Asking)
    }
    pub fn label(self) -> &'static str {
        match self {
            Mood::Idle => l!("ready", "готовий"),
            Mood::Happy => l!("done", "готово"),
            Mood::Thinking => l!("thinking", "думає"),
            Mood::Reading => l!("reading", "читає"),
            Mood::Writing => l!("writing", "пише"),
            Mood::Running => l!("running", "виконує"),
            Mood::Asking => l!("waiting for permission", "чекає дозволу"),
            Mood::Error => l!("error", "помилка"),
        }
    }
}

/// Чи точка сітки 64×64 належить тілу ковадла (для растрової іконки).
fn in_body(x: f32, y: f32) -> bool {
    let top = (9.0..=55.0).contains(&x) && (19.0..=33.0).contains(&y);
    // плечі звужуються до талії
    let waist = (33.0..=43.0).contains(&y) && {
        let k = ((y - 33.0) / 8.0).min(1.0);
        x >= 11.0 + 11.0 * k && x <= 53.0 - 11.0 * k
    };
    let base = (15.0..=49.0).contains(&x) && (43.0..=52.0).contains(&y);
    top || waist || base
}

/// Піксели іконки програми (RGBA, n×n): маскот на темному заокругленому квадраті.
/// Малюється в просторі 64×64 з надвибіркою, тож чітка в будь-якому розмірі (вікно, exe, панель задач).
pub fn app_icon_rgba(n: usize) -> Vec<u8> {
    let bg = [0x16u8, 0x19, 0x20];
    let ss = if n <= 32 { 6 } else { 4 };
    let k = 64.0 / n as f32;
    let r = 14.0;
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0u32; 3];
            let mut inside = 0u32;
            for sy in 0..ss {
                for sx in 0..ss {
                    // точка в просторі 64×64
                    let fx = (x as f32 + (sx as f32 + 0.5) / ss as f32) * k;
                    let fy = (y as f32 + (sy as f32 + 0.5) / ss as f32) * k;
                    let cx = fx.clamp(r, 64.0 - r);
                    let cy = fy.clamp(r, 64.0 - r);
                    if (fx - cx).powi(2) + (fy - cy).powi(2) > r * r {
                        continue;
                    }
                    inside += 1;
                    // маскот трохи збільшено й відцентровано
                    let px = (fx - 32.0) / 1.12 + 32.0;
                    let py = (fy - 32.0) / 1.12 + 35.5;
                    let c = mascot_color_at(px, py).map(|c| [c.r(), c.g(), c.b()]).unwrap_or(bg);
                    for j in 0..3 {
                        acc[j] += c[j] as u32;
                    }
                }
            }
            if inside == 0 {
                continue;
            }
            let i = (y * n + x) * 4;
            let a = inside * 255 / (ss * ss) as u32;
            rgba[i..i + 4].copy_from_slice(&[(acc[0] / inside) as u8, (acc[1] / inside) as u8, (acc[2] / inside) as u8, a as u8]);
        }
    }
    rgba
}

/// Колір точки маскота в сітці 64×64 (спокійний вираз) — для іконки вікна.
pub fn mascot_color_at(x: f32, y: f32) -> Option<Color32> {
    for (cx, cy) in EYES {
        let (px, py) = (cx + 0.6, cy + 0.4);
        if (x - px - 0.9).powi(2) + (y - py + 0.9).powi(2) < 0.8 * 0.8 {
            return Some(Color32::WHITE);
        }
        if (x - px).powi(2) + (y - py).powi(2) < PUPIL_R * PUPIL_R {
            return Some(EYE);
        }
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        if d < SCLERA_R {
            return Some(SCLERA);
        }
        if d < SCLERA_R + 0.8 {
            return Some(STEEL_DARK);
        }
    }
    // усмішка
    let (mx, my) = MOUTH;
    let u = (x - mx) / 3.6;
    if u.abs() <= 1.0 && (y - (my + 1.4 * (1.0 - u * u) - 0.7)).abs() < 0.75 {
        return Some(EYE);
    }
    if in_body(x, y) {
        return Some(if y > 43.0 { STEEL_SHADE } else { STEEL });
    }
    None
}

/// Дуга-парабола: h < 0 — дужка вгору (очі-усмішка), h > 0 — вниз.
fn arc(p: &egui::Painter, c: egui::Pos2, w: f32, h: f32, stroke: Stroke) {
    let pts: Vec<egui::Pos2> = (0..=8)
        .map(|i| {
            let u = i as f32 / 4.0 - 1.0;
            egui::pos2(c.x + u * w, c.y + h * (1.0 - u * u) - h * 0.5)
        })
        .collect();
    p.add(egui::Shape::line(pts, stroke));
}

/// Намалювати маскота в квадраті `rect` з виразом `mood`.
/// `t` — час для анімації, `blink` — заплющені очі, `look` — куди дивитися в спокої (−1..1).
pub fn paint_mascot(p: &egui::Painter, rect: egui::Rect, mood: Mood, t: f64, blink: bool, look: Vec2) {
    let k = rect.width() / 52.0;
    let bob = if mood == Mood::Running { ((t * 9.0).sin().abs() as f32) * 1.2 } else { 0.0 };
    let o = egui::pos2(rect.left() - 6.0 * k, rect.top() - 9.5 * k + bob * k);
    let at = |x: f32, y: f32| egui::pos2(o.x + x * k, o.y + y * k);
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(at(x0, y0), at(x1, y1));
    let detail = k >= 0.7;
    // тіло: основа, талія з плечима, верхня плита
    p.rect_filled(r(15.0, 43.0, 49.0, 52.0), 2.5 * k, STEEL_SHADE);
    p.add(egui::Shape::convex_polygon(vec![at(11.0, 32.0), at(53.0, 32.0), at(42.0, 41.0), at(42.0, 44.0), at(22.0, 44.0), at(22.0, 41.0)], STEEL, Stroke::NONE));
    p.rect_filled(r(9.0, 19.0, 55.0, 33.0), 3.5 * k, STEEL);
    // іскра під час виконання команд
    if mood == Mood::Running {
        let f = (t * 3.0).fract() as f32;
        let c = at(47.0 + f * 5.0, 15.0 - f * 6.0);
        let s = (2.6 * (1.0 - f) + 0.6) * k;
        p.add(egui::Shape::convex_polygon(vec![egui::pos2(c.x, c.y - s), egui::pos2(c.x + s, c.y), egui::pos2(c.x, c.y + s), egui::pos2(c.x - s, c.y)], ACC.linear_multiply(1.0 - f * 0.6), Stroke::NONE));
    }
    let line = Stroke::new((2.0 * k).max(1.1), EYE);
    // напрям погляду (зсув зіниць у межах білка) і розмір білка
    let (gaze, grow) = match mood {
        Mood::Thinking => (Vec2::new(0.9 * (t * 0.8).sin() as f32 + 0.5, -1.0), 0.0),
        Mood::Reading => (Vec2::new((t * 2.6).sin() as f32, 0.45), 0.0),
        Mood::Writing => (Vec2::new(0.35 * (t * 4.0).sin() as f32, 1.0), 0.0),
        Mood::Asking => (Vec2::new(0.0, -0.25), 0.7 + 0.25 * (t * 3.5).sin() as f32),
        Mood::Error => (Vec2::new(0.0, 0.8), -0.2),
        _ => (look, 0.0),
    };
    let sr = SCLERA_R + grow;
    let reach = sr - PUPIL_R - 0.5;
    for (i, (ex, ey)) in EYES.into_iter().enumerate() {
        let side = if i == 0 { -1.0 } else { 1.0 };
        match mood {
            Mood::Happy => arc(p, at(ex, ey + 0.6), 3.4 * k, -3.6 * k, line),
            Mood::Running => {
                // прищур: білок, перекритий повіками
                p.rect_filled(egui::Rect::from_center_size(at(ex, ey + 0.4), Vec2::new(8.4 * k, 3.4 * k)), 1.7 * k, SCLERA);
                p.circle_filled(at(ex, ey + 0.4), 1.6 * k, EYE);
                p.rect_stroke(egui::Rect::from_center_size(at(ex, ey + 0.4), Vec2::new(8.4 * k, 3.4 * k)), 1.7 * k, Stroke::new((0.8 * k).max(0.6), STEEL_DARK));
            }
            _ if blink => {
                arc(p, at(ex, ey + 0.8), 3.4 * k, 1.4 * k, line);
            }
            _ => {
                p.circle_filled(at(ex, ey), sr * k, SCLERA);
                p.circle_stroke(at(ex, ey), sr * k, Stroke::new((0.8 * k).max(0.6), STEEL_DARK));
                let g = if gaze.length() > 1.0 { gaze.normalized() } else { gaze };
                let c = at(ex + g.x * reach, ey + g.y * reach);
                p.circle_filled(c, PUPIL_R * k, EYE);
                if detail {
                    p.circle_filled(egui::pos2(c.x + 0.9 * k, c.y - 0.9 * k), 0.8 * k, Color32::WHITE);
                }
            }
        }
        // брови: (зовнішній кінець, внутрішній кінець) — зсув по y від базової лінії
        if detail {
            let base = ey - sr - 1.6;
            let (outer, inner) = match mood {
                Mood::Thinking => if i == 0 { (-0.2, -0.2) } else { (-1.5, -1.0) },
                Mood::Asking => (-1.0, -1.3),
                Mood::Happy => (-0.6, -0.6),
                Mood::Running => (-0.6, 0.9),
                Mood::Writing => (0.0, 0.4),
                Mood::Error => (0.5, -1.1),
                _ => (0.0, 0.0),
            };
            let (x_out, x_in) = (ex + side * 3.4, ex - side * 0.8);
            p.line_segment([at(x_out, base + outer), at(x_in, base + inner)], Stroke::new((1.5 * k).max(1.0), STEEL_DARK));
        }
    }
    // рот
    let (mx, my) = MOUTH;
    let ms = Stroke::new((1.6 * k).max(1.0), EYE);
    match mood {
        Mood::Happy => {
            // широка відкрита усмішка
            let pts: Vec<egui::Pos2> = (0..=10).map(|i| { let u = i as f32 / 5.0 - 1.0; at(mx + u * 4.6, my - 0.8 + 3.0 * (1.0 - u * u)) }).collect();
            p.add(egui::Shape::convex_polygon(pts, EYE, Stroke::NONE));
            if detail {
                p.circle_filled(at(mx, my + 1.4), 1.1 * k, ACC);
            }
        }
        Mood::Asking => {
            p.circle_stroke(at(mx, my + 0.4), 1.3 * k, ms);
        }
        Mood::Error => arc(p, at(mx, my + 0.8), 3.2 * k, -1.6 * k, ms),
        Mood::Thinking => {
            p.line_segment([at(mx - 1.6, my + 0.4), at(mx + 2.6, my - 0.2)], ms);
        }
        Mood::Running | Mood::Reading => {
            p.line_segment([at(mx - 2.4, my + 0.3), at(mx + 2.4, my + 0.3)], ms);
        }
        _ => arc(p, at(mx, my), 3.6 * k, 1.4 * k, ms),
    }
}

/// Маскот-віджет: квадрат `side`, вираз за настроєм.
/// У спокої стежить очима за курсором і зрідка моргає (кадр раз на кілька секунд, без постійної перемальовки).
pub fn mascot(ui: &mut egui::Ui, side: f32, mood: Mood, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
    let t = ui.input(|i| i.time);
    let mood = if mood == Mood::Idle && resp.hovered() { Mood::Happy } else { mood };
    // куди дивитися: на курсор, якщо він у вікні
    let look = ui
        .input(|i| i.pointer.hover_pos())
        .map(|pos| {
            let d = pos - rect.center();
            let m = (d.length() / (side * 3.0)).min(1.0);
            if d.length() < 1.0 { Vec2::ZERO } else { d.normalized() * m }
        })
        .unwrap_or(Vec2::ZERO);
    // моргання: 0.14 с кожні ~4.7 с (у кожного віджета свій зсув)
    let period = 4.7;
    let phase = (t + rect.left() as f64 * 0.013).rem_euclid(period);
    let blink = matches!(mood, Mood::Idle | Mood::Thinking | Mood::Reading | Mood::Writing | Mood::Asking) && phase < 0.14;
    paint_mascot(ui.painter(), rect, mood, t, blink, look);
    let ms = |s: f64| std::time::Duration::from_secs_f64(s.max(0.016));
    if mood.animated() {
        ui.ctx().request_repaint_after(ms(0.04));
    } else if mood == Mood::Idle {
        // наступна подія — початок або кінець моргання
        let next = if phase < 0.14 { 0.14 - phase } else { period - phase };
        ui.ctx().request_repaint_after(ms(next));
    } else if mood == Mood::Happy {
        ui.ctx().request_repaint_after(ms(0.6));
    }
    if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip)
    }
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn icon_is_opaque_in_the_middle() {
        let px = super::app_icon_rgba(32);
        assert_eq!(px.len(), 32 * 32 * 4);
        assert_eq!(px[(16 * 32 + 16) * 4 + 3], 255);
        assert_eq!(px[3], 0, "кут прозорий");
    }

    /// `ICON_OUT=<тека> cargo test write_icon_sizes -- --ignored` — сирі RGBA для assets/damask.ico.
    #[test]
    #[ignore]
    fn write_icon_sizes() {
        let dir = std::env::var("ICON_OUT").expect("ICON_OUT");
        for n in [16usize, 20, 24, 32, 40, 48, 64, 128, 256] {
            std::fs::write(format!("{dir}/icon{n}.rgba"), super::app_icon_rgba(n)).unwrap();
        }
    }
}
