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
            ui.add(egui::Label::new(bold(h, [18.0, 16.0, 14.5][lvl.min(3) - 1])).wrap());
        } else if t == "---" || t == "***" {
            flush(ui, &mut para);
            ui.separator();
        } else if let Some(rest) = bullet(t) {
            flush(ui, &mut para);
            let indent = (line.len() - t.len()) as f32 * 4.0;
            ui.horizontal_top(|ui| {
                ui.add_space(4.0 + indent);
                if !rest.0.is_empty() {
                    ui.label(RichText::new(rest.0).color(ACC));
                }
                let rem = ui.available_width().max(60.0);
                ui.allocate_ui_with_layout(egui::vec2(rem, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_max_width(rem);
                    inline(ui, rest.1, 14.0, TX);
                });
            });
        } else if let Some(q) = t.strip_prefix('>') {
            flush(ui, &mut para);
            let q_max = (ui.available_width() - 12.0).max(60.0);
            egui::Frame::none().inner_margin(egui::Margin { left: 10.0, right: 0.0, top: 2.0, bottom: 2.0 }).show(ui, |ui| {
                ui.set_max_width(q_max);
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
    let max_w = ui.available_width().max(80.0);
    let inner_max = (max_w - 22.0).max(60.0);
    let cols = cells.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let cell_w = ((inner_max - (cols.saturating_sub(1) as f32 * 18.0)) / cols as f32).clamp(110.0, 320.0);
    egui::Frame::none().stroke(Stroke::new(1.0, LINE)).rounding(8.0).inner_margin(egui::Margin::symmetric(10.0, 6.0)).show(ui, |ui| {
        ui.set_max_width(inner_max);
        egui::ScrollArea::horizontal()
            .id_salt(("md_tbl_h", salt))
            .max_width(inner_max)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Grid::new(("md_table", salt)).striped(true).spacing(egui::vec2(18.0, 6.0)).show(ui, |ui| {
                    for (i, row) in cells.iter().enumerate() {
                        for c in row {
                            ui.allocate_ui_with_layout(egui::vec2(cell_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_max_width(cell_w);
                                if i == 0 && has_header {
                                    ui.add(egui::Label::new(bold(c.replace("**", ""), 13.0)).wrap());
                                } else {
                                    inline(ui, c, 13.0, TX);
                                }
                            });
                        }
                        ui.end_row();
                    }
                });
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
    job.wrap.max_width = ui.available_width().max(40.0);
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
    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
}

const CODE_FONT_SIZE: f32 = 12.5;
const CODE_LINE_HEIGHT: f32 = 18.0;
const PLAIN_CODE: Color32 = Color32::from_rgb(0xc9, 0xd4, 0xf2);
const COMMENT_COLOR: Color32 = Color32::from_rgb(0x6e, 0x77, 0x8b);
const DIFF_ADD_BG: Color32 = Color32::from_rgb(0x12, 0x26, 0x1a);
const DIFF_DEL_BG: Color32 = Color32::from_rgb(0x28, 0x15, 0x1b);

fn code_fmt(color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::monospace(CODE_FONT_SIZE),
        color,
        line_height: Some(CODE_LINE_HEIGHT),
        ..Default::default()
    }
}

fn keyword_color(word: &str) -> Option<Color32> {
    match word {
        "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "if" | "else" | "for"
        | "while" | "match" | "return" | "use" | "mod" | "def" | "class" | "async" | "await"
        | "import" | "from" | "const" | "function" | "var" | "local" | "type" | "trait"
        | "where" | "loop" | "break" | "continue" | "in" | "as" | "crate" | "super"
        | "unsafe" | "ref" | "move" | "dyn" | "export" | "default" | "try" | "catch"
        | "throw" | "new" | "elif" | "pass" | "with" | "yield" | "lambda" => Some(ACC),
        "true" | "false" | "null" | "None" | "Some" | "Ok" | "Err" | "Result" | "Option"
        | "self" | "Self" => Some(BLUE),
        _ => None,
    }
}

fn highlight_line(job: &mut LayoutJob, line: &str, allow_hash_comment: bool) {
    let b = line.as_bytes();
    let len = b.len();
    let mut i = 0;
    let mut plain_start = 0;

    let flush_plain = |job: &mut LayoutJob, start: usize, end: usize| {
        if end > start {
            job.append(&line[start..end], 0.0, code_fmt(PLAIN_CODE));
        }
    };

    while i < len {
        if b[i] >= 0x80 {
            i += line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            continue;
        }
        if line[i..].starts_with("//")
            || (allow_hash_comment
                && b[i] == b'#'
                && !line[i..].starts_with("#[")
                && !line[i..].starts_with("#!["))
        {
            flush_plain(job, plain_start, i);
            let mut fmt = code_fmt(COMMENT_COLOR);
            fmt.italics = true;
            job.append(&line[i..], 0.0, fmt);
            plain_start = len;
            break;
        }
        if b[i] == b'"' || b[i] == b'\'' {
            let quote = b[i];
            let mut j = i + 1;
            let mut closed = false;
            while j < len {
                if b[j] >= 0x80 {
                    j += line[j..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                } else if b[j] == b'\\' {
                    j += 1;
                    if j < len {
                        j += line[j..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    }
                } else if b[j] == quote {
                    j += 1;
                    closed = true;
                    break;
                } else {
                    j += 1;
                }
            }
            if quote == b'"' || closed {
                flush_plain(job, plain_start, i);
                job.append(&line[i..j], 0.0, code_fmt(GREEN));
                i = j;
                plain_start = j;
                continue;
            }
            i += 1;
            continue;
        }
        let prev_ident = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if b[i].is_ascii_digit() && !prev_ident {
            let mut j = i + 1;
            while j < len {
                if b[j].is_ascii_alphanumeric()
                    || b[j] == b'_'
                    || (b[j] == b'.' && b.get(j + 1).is_some_and(|c| c.is_ascii_digit()))
                {
                    j += 1;
                } else {
                    break;
                }
            }
            flush_plain(job, plain_start, i);
            job.append(&line[i..j], 0.0, code_fmt(YELLOW));
            i = j;
            plain_start = j;
            continue;
        }
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let mut j = i + 1;
            while j < len && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let word = &line[i..j];
            if let Some(col) = keyword_color(word) {
                flush_plain(job, plain_start, i);
                job.append(word, 0.0, code_fmt(col));
                plain_start = j;
            }
            i = j;
            continue;
        }
        i += 1;
    }

    flush_plain(job, plain_start, len);
}

fn highlight_code(lang: &str, code: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    let is_diff = lang.eq_ignore_ascii_case("diff") || lang.eq_ignore_ascii_case("patch");
    let allow_hash_comment = !matches!(
        lang.to_ascii_lowercase().as_str(),
        "c" | "cpp" | "c++" | "cc" | "h" | "hpp" | "rust" | "rs" | "css" | "html" | "xml" | "csharp" | "cs" | "java" | "js" | "ts" | "jsx" | "tsx" | "go"
    );

    for (li, line) in code.split('\n').enumerate() {
        if li > 0 {
            job.append("\n", 0.0, code_fmt(PLAIN_CODE));
        }
        if is_diff {
            if line.starts_with("+++") {
                job.append(line, 0.0, code_fmt(GREEN));
            } else if line.starts_with("---") {
                job.append(line, 0.0, code_fmt(RED));
            } else if line.starts_with("@@") {
                job.append(line, 0.0, code_fmt(BLUE));
            } else if line.starts_with("diff ") || line.starts_with("index ") {
                job.append(line, 0.0, code_fmt(DIM));
            } else if line.starts_with('+') {
                let mut fmt = code_fmt(GREEN);
                fmt.background = DIFF_ADD_BG;
                job.append(line, 0.0, fmt);
            } else if line.starts_with('-') {
                let mut fmt = code_fmt(RED);
                fmt.background = DIFF_DEL_BG;
                job.append(line, 0.0, fmt);
            } else {
                job.append(line, 0.0, code_fmt(PLAIN_CODE));
            }
        } else {
            highlight_line(&mut job, line, allow_hash_comment);
        }
    }
    job
}

fn plain_gutter_job(line_count: usize, digits: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = code_fmt(FAINT);
    for idx in 1..=line_count {
        if idx > 1 {
            job.append("\n", 0.0, fmt.clone());
        }
        job.append(&format!("{idx:>digits$}"), 0.0, fmt.clone());
    }
    job
}

fn wrapped_gutter_job(galley: &egui::Galley, digits: usize) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = code_fmt(FAINT);
    let mut line_no = 1usize;
    let mut at_line_start = true;
    for (ri, row) in galley.rows.iter().enumerate() {
        if ri > 0 {
            job.append("\n", 0.0, fmt.clone());
        }
        if at_line_start {
            job.append(&format!("{line_no:>digits$}"), 0.0, fmt.clone());
            line_no += 1;
        }
        at_line_start = row.ends_with_newline;
    }
    job
}

fn code_block(ui: &mut egui::Ui, lang: &str, code: &str, salt: u64) {
    let norm = code.replace('\t', "    ");
    let lines: Vec<&str> = norm.split('\n').collect();
    let n_lines = if code.is_empty() { 0 } else { lines.len() };
    let wrap_id = ui.id().with(("wrap", salt));
    let mut wrap = ui.ctx().data(|d| d.get_temp::<bool>(wrap_id)).unwrap_or(false);

    let block_w = ui.available_width().max(120.0);
    let hdr_w = (block_w - 24.0).max(80.0);
    let inner_w = (block_w - 26.0).max(80.0);

    egui::Frame::none()
        .fill(CODE_BG)
        .stroke(Stroke::new(1.0, LINE))
        .rounding(10.0)
        .inner_margin(egui::Margin::same(0.0))
        .outer_margin(egui::Margin::symmetric(0.0, 4.0))
        .show(ui, |ui| {
            ui.set_min_width(block_w);
            ui.set_max_width(block_w);
            ui.spacing_mut().item_spacing.y = 0.0;

            let hdr = egui::Frame::none()
                .fill(CARD)
                .rounding(egui::Rounding { nw: 9.0, ne: 9.0, sw: 0.0, se: 0.0 })
                .inner_margin(egui::Margin::symmetric(12.0, 4.0))
                .show(ui, |ui| {
                    ui.set_min_width(hdr_w);
                    ui.set_max_width(hdr_w);
                    ui.horizontal(|ui| {
                        let lang_label = if lang.is_empty() { l!("code", "код") } else { lang };
                        egui::Frame::none()
                            .fill(CARD2)
                            .rounding(5.0)
                            .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new(lang_label).monospace().size(11.0).color(DIM));
                            });
                        let lines_text = if n_lines == 1 {
                            l!("1 line", "1 ряд.").to_string()
                        } else {
                            lf!("{n_lines} lines", "{n_lines} ряд.")
                        };
                        ui.label(faint(lines_text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let copy_id = ui.id().with(("copy", salt));
                            let copied = ui.ctx().data(|d| d.get_temp::<f64>(copy_id)).map(|t| ui.input(|i| i.time) - t < 1.5).unwrap_or(false);
                            if icon(ui, if copied { l!("✓ copied", "✓ скопійовано") } else { l!("⧉ copy", "⧉ копіювати") }, l!("Copy code", "Копіювати код")).clicked() {
                                ui.ctx().copy_text(code.to_string());
                                let now = ui.input(|i| i.time);
                                ui.ctx().data_mut(|d| d.insert_temp(copy_id, now));
                            }
                            if chip(ui, l!("↩ Wrap", "↩ Перенос"), wrap).on_hover_text(l!("Toggle line wrap", "Увімкнути/вимкнути перенесення рядків")).clicked() {
                                wrap = !wrap;
                                ui.ctx().data_mut(|d| d.insert_temp(wrap_id, wrap));
                            }
                        });
                    });
                });
            let hr = hdr.response.rect;
            ui.painter().hline(hr.x_range(), hr.bottom(), Stroke::new(1.0, LINE_SOFT));

            egui::Frame::none().inner_margin(egui::Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                let mut job = highlight_code(lang, &norm);
                let show_gutter = lines.len() >= 3;
                if !show_gutter {
                    if wrap {
                        job.wrap.max_width = inner_w;
                        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                    } else {
                        job.wrap.max_width = f32::INFINITY;
                        egui::ScrollArea::horizontal()
                            .id_salt(("code_h", salt))
                            .max_width(inner_w)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend).selectable(true));
                            });
                    }
                    return;
                }

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let total_w = inner_w;
                    let digits = lines.len().to_string().len();
                    let num_w = ui.painter().layout_no_wrap("8".repeat(digits), FontId::monospace(CODE_FONT_SIZE), FAINT).size().x;
                    let pad_left = 10.0;
                    let pad_right = 10.0;
                    let code_w = (total_w - num_w - pad_left - pad_right).max(60.0);

                    let gutter_job = if wrap {
                        job.wrap.max_width = code_w;
                        let galley = ui.painter().layout_job(job.clone());
                        wrapped_gutter_job(&galley, digits)
                    } else {
                        job.wrap.max_width = f32::INFINITY;
                        plain_gutter_job(lines.len(), digits)
                    };

                    let g = ui.add(egui::Label::new(gutter_job).wrap_mode(egui::TextWrapMode::Extend).selectable(false));
                    ui.add_space(pad_left);
                    let sep_x = g.rect.right() + pad_left * 0.5;
                    ui.painter().vline(sep_x, g.rect.y_range(), Stroke::new(1.0, LINE_SOFT));
                    ui.add_space(pad_right);

                    if wrap {
                        ui.vertical(|ui| {
                            ui.set_width(code_w);
                            ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                        });
                    } else {
                        egui::ScrollArea::horizontal()
                            .id_salt(("code_h", salt))
                            .max_width(code_w)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend).selectable(true));
                            });
                    }
                });
            });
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
