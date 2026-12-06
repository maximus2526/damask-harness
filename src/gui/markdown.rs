//! Мінімальний Markdown: заголовки, списки, цитати, код-блоки з копіюванням,
//! inline `код` і **жирний**. Без залежностей; макет кешується egui.
use super::theme::*;
use eframe::egui::{self, text::LayoutJob, Color32, FontId, RichText, Stroke, TextFormat};

pub fn render(ui: &mut egui::Ui, text: &str, salt: u64) {
    let mut lines = text.lines().peekable();
    let mut para: Vec<&str> = Vec::new();
    let mut block = 0u64;
    let flush = |ui: &mut egui::Ui, para: &mut Vec<&str>| {
        if !para.is_empty() {
            inline(ui, &para.join("\n"), 14.0, TX);
            para.clear();
        }
    };
    while let Some(line) = lines.next() {
        let t = line.trim_start();
        if let Some(lang) = t.strip_prefix("```") {
            flush(ui, &mut para);
            let mut code = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with("```") {
                    break;
                }
                code.push(l);
            }
            block += 1;
            code_block(ui, lang.trim(), &code.join("\n"), salt.wrapping_add(block));
        } else if t.is_empty() {
            flush(ui, &mut para);
            ui.add_space(2.0);
        } else if let Some((lvl, h)) = heading(t) {
            flush(ui, &mut para);
            ui.add_space(4.0);
            ui.label(bold(h, [18.0, 16.0, 14.5][lvl.min(3) - 1]));
        } else if t == "---" || t == "***" {
            flush(ui, &mut para);
            ui.separator();
        } else if let Some(rest) = bullet(t) {
            flush(ui, &mut para);
            let indent = (line.len() - t.len()) as f32 * 4.0;
            ui.horizontal_wrapped(|ui| {
                ui.add_space(4.0 + indent);
                ui.label(RichText::new(rest.0).color(ACC));
                inline(ui, rest.1, 14.0, TX);
            });
        } else if let Some(q) = t.strip_prefix('>') {
            flush(ui, &mut para);
            egui::Frame::none().inner_margin(egui::Margin { left: 10.0, right: 0.0, top: 2.0, bottom: 2.0 }).show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().vline(r.left() - 8.0, r.y_range(), Stroke::new(2.0, LINE));
                inline(ui, q.trim(), 13.5, DIM);
            });
        } else if t.starts_with('|') {
            flush(ui, &mut para);
            let mut rows = vec![t];
            while let Some(n) = lines.peek() {
                if n.trim_start().starts_with('|') {
                    rows.push(lines.next().unwrap_or_default().trim_start());
                } else {
                    break;
                }
            }
            block += 1;
            table(ui, &rows, salt.wrapping_add(block));
        } else {
            para.push(line);
        }
    }
    flush(ui, &mut para);
}

/// Рядок таблиці → клітинки; None для роздільника |---|:---|.
pub fn table_cells(row: &str) -> Option<Vec<String>> {
    let r = row.trim();
    if r.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
        return None;
    }
    let inner = r.strip_prefix('|').unwrap_or(r);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    Some(inner.split('|').map(|c| c.trim().to_string()).collect())
}

fn table(ui: &mut egui::Ui, rows: &[&str], salt: u64) {
    let cells: Vec<Vec<String>> = rows.iter().filter_map(|r| table_cells(r)).collect();
    if cells.is_empty() {
        return;
    }
    let has_header = rows.get(1).map(|r| table_cells(r).is_none()).unwrap_or(false);
    egui::Frame::none().stroke(Stroke::new(1.0, LINE)).rounding(8.0).inner_margin(egui::Margin::symmetric(10.0, 6.0)).show(ui, |ui| {
        egui::Grid::new(("md_table", salt)).striped(true).spacing(egui::vec2(18.0, 6.0)).show(ui, |ui| {
            for (i, row) in cells.iter().enumerate() {
                for c in row {
                    if i == 0 && has_header {
                        ui.label(bold(c.replace("**", ""), 13.0));
                    } else {
                        inline(ui, c, 13.0, TX);
                    }
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(4.0);
}

fn heading(t: &str) -> Option<(usize, &str)> {
    let n = t.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&n).then(|| t[n..].strip_prefix(' ')).flatten().map(|h| (n, h))
}

fn bullet(t: &str) -> Option<(&'static str, &str)> {
    for p in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(r) = t.strip_prefix(p) {
            let mark = match p {
                "- [ ] " => "☐",
                "- [x] " => "☑",
                _ => "•",
            };
            return Some((mark, r));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 4 && t[digits..].starts_with(". ") {
        // номер лишаємо у тексті
        return Some(("", t));
    }
    None
}

/// Inline-форматування: `код`, **жирний**.
pub fn inline(ui: &mut egui::Ui, s: &str, size: f32, color: Color32) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let normal = TextFormat { font_id: FontId::proportional(size), color, ..Default::default() };
    let strong = TextFormat { font_id: FontId::new(size, bold_family()), color: Color32::WHITE, ..Default::default() };
    let code = TextFormat { font_id: FontId::monospace(size - 1.5), color: GREEN, background: CODE_BG, ..Default::default() };
    let mut rest = s;
    let mut is_bold = false;
    while !rest.is_empty() {
        let next_code = rest.find('`');
        let next_bold = rest.find("**");
        match (next_code, next_bold) {
            (Some(c), b) if b.map(|b| c < b).unwrap_or(true) => {
                job.append(&rest[..c], 0.0, if is_bold { strong.clone() } else { normal.clone() });
                let after = &rest[c + 1..];
                match after.find('`') {
                    Some(e) => {
                        job.append(&after[..e], 0.0, code.clone());
                        rest = &after[e + 1..];
                    }
                    None => {
                        job.append(&rest[c..], 0.0, normal.clone());
                        rest = "";
                    }
                }
            }
            (_, Some(b)) => {
                job.append(&rest[..b], 0.0, if is_bold { strong.clone() } else { normal.clone() });
                is_bold = !is_bold;
                rest = &rest[b + 2..];
            }
            _ => {
                job.append(rest, 0.0, if is_bold { strong.clone() } else { normal.clone() });
                rest = "";
            }
        }
    }
    ui.label(job);
}

fn code_block(ui: &mut egui::Ui, lang: &str, code: &str, salt: u64) {
    egui::Frame::none()
        .fill(CODE_BG)
        .stroke(Stroke::new(1.0, LINE))
        .rounding(10.0)
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .outer_margin(egui::Margin::symmetric(0.0, 4.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(faint(if lang.is_empty() { l!("code", "код") } else { lang }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let id = ui.id().with(("copy", salt));
                    let copied = ui.ctx().data(|d| d.get_temp::<f64>(id)).map(|t| ui.input(|i| i.time) - t < 1.5).unwrap_or(false);
                    if icon(ui, if copied { l!("✓ copied", "✓ скопійовано") } else { l!("⧉ copy", "⧉ копіювати") }, l!("Copy code", "Копіювати код")).clicked() {
                        ui.ctx().copy_text(code.to_string());
                        let now = ui.input(|i| i.time);
                        ui.ctx().data_mut(|d| d.insert_temp(id, now));
                    }
                });
            });
            ui.add(egui::Label::new(RichText::new(code).monospace().size(12.5).color(Color32::from_rgb(0xc9, 0xd4, 0xf2))).wrap());
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows() {
        assert_eq!(table_cells("| a | **b** |").unwrap(), vec!["a", "**b**"]);
        assert!(table_cells("|---|:--:|").is_none());
        assert_eq!(table_cells("|x|").unwrap(), vec!["x"]);
    }

    #[test]
    fn parsers() {
        assert_eq!(heading("## Заголовок"), Some((2, "Заголовок")));
        assert_eq!(heading("#хештег"), None);
        assert_eq!(bullet("- пункт").map(|b| b.1), Some("пункт"));
        assert_eq!(bullet("12. крок").map(|b| b.1), Some("12. крок"));
        assert!(bullet("2026 рік").is_none());
    }
}
