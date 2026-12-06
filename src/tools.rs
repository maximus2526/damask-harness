//! Вбудовані тули. Усі шляхи — відносно папки проєкту сесії.
//! Вивід обрізається, щоб не роздувати контекст локальної моделі.
use crate::openai::ToolDef;
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Ліміт виводу тула (символи). ~1.7k токенів.
pub const OUT_CAP: usize = 6000;
const SKIP_DIRS: [&str; 6] = ["target", ".git", "node_modules", ".venv", "__pycache__", "dist"];

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Контекст виконання тула.
pub struct ToolCtx<'a> {
    pub cwd: &'a Path,
    pub cancel: &'a AtomicBool,
    /// Папка контрольної точки ходу: оригінали файлів перед write/edit.
    pub snap: Option<&'a Path>,
}

impl ToolCtx<'_> {
    fn snapshot(&self, file: &Path) {
        if let Some(dir) = self.snap {
            crate::checkpoint::snapshot(dir, file);
        }
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Обрізати початок (для read/grep/ls).
pub fn cap_head(s: String, hint: &str) -> String {
    if s.len() <= OUT_CAP {
        return s;
    }
    let end = floor_boundary(&s, OUT_CAP);
    format!("{}\n…[обрізано {} байт]{hint}", &s[..end], s.len() - end)
}

/// Зберегти початок і кінець (помилки компіляторів/тестів зазвичай унизу).
pub fn cap_head_tail(s: String) -> String {
    if s.len() <= OUT_CAP {
        return s;
    }
    let head = floor_boundary(&s, OUT_CAP / 4);
    let mut tail = s.len() - OUT_CAP * 3 / 4;
    while !s.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}\n…[пропущено {} байт]…\n{}", &s[..head], tail - head, &s[tail..])
}

/// Синоніми імен аргументів, які плутають малі моделі.
fn aliases(key: &str) -> &'static [&'static str] {
    match key {
        "path" => &["file_path", "filepath", "file", "filename", "dir", "directory"],
        "cmd" => &["command", "script", "shell"],
        "old_text" => &["old_string", "old", "search", "find", "original"],
        "new_text" => &["new_string", "new", "replace", "replacement"],
        "content" => &["contents", "text", "data", "body"],
        "pattern" => &["query", "regex", "search", "text"],
        "url" => &["link", "href"],
        _ => &[],
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    if args.get(key).is_none() {
        for k in aliases(key) {
            if let Some(v) = args.get(*k).and_then(|v| v.as_str()) {
                return Ok(v);
            }
        }
    }
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("ERROR: argument '{key}' is missing or not a string"))
}

fn resolve(cwd: &Path, p: &str) -> PathBuf {
    let path = Path::new(p.trim());
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// Відносний шлях для виводу (коротше = менше токенів).
fn rel(cwd: &Path, p: &Path) -> String {
    p.strip_prefix(cwd).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

// --- bash (cmd.exe) ------------------------------------------------------
fn run_bash(args: &Value, ctx: &ToolCtx) -> String {
    let cmd = match str_arg(args, "cmd").or_else(|_| str_arg(args, "command")) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let timeout = args.get("timeout").and_then(|v| v.as_u64()).unwrap_or(120).clamp(1, 1800);
    run_shell(cmd, ctx.cwd, Duration::from_secs(timeout), ctx.cancel)
}

/// Запуск команди з таймаутом і скасуванням (вбиває все дерево процесів).
pub fn run_shell(cmd: &str, cwd: &Path, timeout: Duration, cancel: &AtomicBool) -> String {
    let mut c = shell_command(cmd);
    c.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return format!("ERROR: cannot start shell: {e}"),
    };
    // Читачі пишуть у спільні буфери: якщо фоновий онук тримає пайп відкритим,
    // ми не чекаємо його вічно, а забираємо те, що вже прочитано.
    let spawn_reader = |pipe: Option<Box<dyn Read + Send>>| {
        let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let (b2, d2) = (buf.clone(), done.clone());
        std::thread::spawn(move || {
            if let Some(mut p) = pipe {
                let mut chunk = [0u8; 8192];
                loop {
                    match p.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut b) = b2.lock() {
                                // захист пам'яті: зберігаємо не більше 4 МБ
                                if b.len() < 4 << 20 {
                                    b.extend_from_slice(&chunk[..n]);
                                }
                            }
                        }
                    }
                }
            }
            d2.store(true, Ordering::Relaxed);
        });
        (buf, done)
    };
    let (out_buf, out_done) = spawn_reader(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let (err_buf, err_done) = spawn_reader(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    let mut note = String::new();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(e) => {
                note = format!("\n[wait error: {e}]");
                break None;
            }
        }
        if cancel.load(Ordering::Relaxed) || start.elapsed() > timeout {
            note = if cancel.load(Ordering::Relaxed) {
                "\n[cancelled by user]".into()
            } else {
                format!("\n[TIMEOUT after {}s — process killed. For servers/watchers use `start \"\" cmd /c ...` so the command returns immediately]", timeout.as_secs())
            };
            kill_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    // дочекатися читачів, але не довше 1.5 с
    let grace = Instant::now();
    while !(out_done.load(Ordering::Relaxed) && err_done.load(Ordering::Relaxed)) && grace.elapsed() < Duration::from_millis(1500) {
        std::thread::sleep(Duration::from_millis(15));
    }
    if !(out_done.load(Ordering::Relaxed) && err_done.load(Ordering::Relaxed)) {
        note.push_str("\n[a background process is still running and holds the output; returned what was printed so far]");
    }
    let stdout = out_buf.lock().map(|b| b.clone()).unwrap_or_default();
    let stderr = err_buf.lock().map(|b| b.clone()).unwrap_or_default();
    let mut text = decode_console(&stdout);
    let err = decode_console(&stderr);
    if !err.trim().is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(err.trim_end());
    }
    if let Some(st) = status {
        if !st.success() {
            text.push_str(&format!("\n[exit {}]", st.code().unwrap_or(-1)));
        }
    }
    text.push_str(&note);
    let text = text.replace("\r\n", "\n");
    if text.trim().is_empty() {
        "(no output, exit 0)".into()
    } else {
        cap_head_tail(text)
    }
}

#[cfg(windows)]
fn shell_command(cmd: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("cmd.exe");
    // cmd /C виконує лише перший рядок — багаторядковий скрипт зшиваємо в один
    let cmd = join_cmd_lines(cmd);
    // raw_arg — без зайвого екранування лапок; /S знімає лише зовнішні лапки
    c.arg("/D").arg("/S").arg("/C").raw_arg(format!("\"{cmd}\""));
    c.creation_flags(CREATE_NO_WINDOW);
    // Python та інші — UTF-8 у пайп
    c.env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1");
    c
}

/// Багаторядкова команда → один рядок для `cmd /C` (який після першого переносу все відкидає):
/// рядки через ` & `, як у .bat; `(`/`)`-блоки, `^`-перенос і хвости `&`/`|` зшиваються пробілом,
/// коментарі `rem`/`::` пропускаються (інакше `rem` проковтнув би решту рядка).
#[cfg_attr(not(windows), allow(dead_code))]
fn join_cmd_lines(cmd: &str) -> String {
    if !cmd.contains('\n') {
        return cmd.to_string();
    }
    let mut out = String::new();
    for line in cmd.split('\n').map(str::trim) {
        let low = line.to_ascii_lowercase();
        if line.is_empty() || low == "rem" || low.starts_with("rem ") || line.starts_with("::") {
            continue;
        }
        if out.ends_with('^') {
            out.pop();
        } else if out.ends_with(['(', '&', '|']) || line.starts_with([')', '&', '|']) {
            out.push(' ');
        } else if !out.is_empty() {
            out.push_str(" & ");
        }
        out.push_str(line);
    }
    out
}

/// Декодування виводу консольних програм: рядок UTF-8, інакше OEM-кодування (cp866 тощо).
/// Без консолі `chcp 65001` не діє, тож вбудовані команди cmd пишуть в OEM.
pub fn decode_console(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for (i, line) in bytes.split(|&b| b == b'\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        match std::str::from_utf8(line) {
            Ok(s) => out.push_str(s),
            Err(_) => out.push_str(&oem_decode(line)),
        }
    }
    out
}

#[cfg(windows)]
fn oem_decode(b: &[u8]) -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(cp: u32, flags: u32, src: *const u8, n: i32, dst: *mut u16, m: i32) -> i32;
    }
    const CP_OEMCP: u32 = 1;
    if b.is_empty() {
        return String::new();
    }
    unsafe {
        let n = MultiByteToWideChar(CP_OEMCP, 0, b.as_ptr(), b.len() as i32, std::ptr::null_mut(), 0);
        if n <= 0 {
            return String::from_utf8_lossy(b).into_owned();
        }
        let mut w = vec![0u16; n as usize];
        MultiByteToWideChar(CP_OEMCP, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
        String::from_utf16_lossy(&w)
    }
}

#[cfg(not(windows))]
fn oem_decode(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[cfg(not(windows))]
fn shell_command(cmd: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(cmd);
    c
}

#[cfg(windows)]
pub fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
pub fn kill_tree(_pid: u32) {}

// --- read ---------------------------------------------------------------
fn run_read(args: &Value, ctx: &ToolCtx) -> String {
    let p = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let path = resolve(ctx.cwd, p);
    let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(400).clamp(1, 2000) as usize;
    if let Some(mime) = crate::openai::image_mime(p) {
        return format!("[MEDIA:{}] (image {mime})", path.display());
    }
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => return format!("ERROR: cannot read {p}: {e}"),
    };
    if bytes.iter().take(4096).any(|&b| b == 0) {
        return format!("ERROR: {p} is a binary file ({} bytes)", bytes.len());
    }
    let s = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = s.lines().collect();
    let total = lines.len();
    if offset > total.max(1) {
        return format!("ERROR: offset {offset} is past the end ({total} lines)");
    }
    let start = offset - 1;
    let end = (start + limit).min(total);
    let mut out: String = lines[start..end]
        .iter()
        .enumerate()
        .map(|(i, l)| format!("{}| {}", start + i + 1, l))
        .collect::<Vec<_>>()
        .join("\n");
    if end < total {
        out.push_str(&format!("\n…[{total} lines total; continue with offset={}]", end + 1));
    }
    cap_head(out, " (use offset/limit)")
}

// --- write --------------------------------------------------------------
fn run_write(args: &Value, ctx: &ToolCtx) -> String {
    let p = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let content = match str_arg(args, "content") {
        Ok(c) => c,
        Err(e) => return e,
    };
    let path = resolve(ctx.cwd, p);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let existed = path.exists();
    ctx.snapshot(&path);
    match fs::write(&path, content) {
        Ok(_) => format!(
            "{} {p}: {} lines, {} bytes",
            if existed { "overwrote" } else { "created" },
            content.lines().count(),
            content.len()
        ),
        Err(e) => format!("ERROR: cannot write {p}: {e}"),
    }
}

// --- edit (заміна; терпить розбіжності у відступах; кілька правок за раз) ----
fn run_edit(args: &Value, ctx: &ToolCtx) -> String {
    let p = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let all = args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
    // список правок: edits=[{old_text,new_text}] або одна пара
    let mut pairs: Vec<(String, String)> = Vec::new();
    if let Some(arr) = args.get("edits").and_then(|v| v.as_array()) {
        for (i, e) in arr.iter().enumerate() {
            match (str_arg(e, "old_text"), str_arg(e, "new_text")) {
                (Ok(o), Ok(n)) => pairs.push((o.to_string(), n.to_string())),
                _ => return format!("ERROR: edits[{i}] needs old_text and new_text"),
            }
        }
    } else {
        match (str_arg(args, "old_text"), str_arg(args, "new_text")) {
            (Ok(o), Ok(n)) => pairs.push((o.to_string(), n.to_string())),
            (Err(e), _) | (_, Err(e)) => return e,
        }
    }
    let path = resolve(ctx.cwd, p);
    let orig = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => return format!("ERROR: cannot read {p}: {e}"),
    };
    let mut s = orig.clone();
    let mut notes: Vec<String> = Vec::new();
    for (k, (old, new)) in pairs.iter().enumerate() {
        let tag = if pairs.len() > 1 { format!("edit {}: ", k + 1) } else { String::new() };
        match apply_edit(&s, old, new, all) {
            Ok(r) => {
                s = r.text;
                notes.push(format!("{tag}{} replacement(s) at line {}{}", r.count, r.line, if r.fuzzy { " (matched ignoring indentation)" } else { "" }));
            }
            // атомарно: жодна правка не застосовується, якщо одна не вдалась
            Err(e) => return format!("ERROR: {tag}{e} in {p}. No changes were made."),
        }
    }
    if s == orig {
        return format!("ERROR: edit left {p} unchanged (new_text equals old_text)");
    }
    ctx.snapshot(&path);
    match fs::write(&path, &s) {
        Ok(_) => format!("edited {p}: {}", notes.join("; ")),
        Err(e) => format!("ERROR: cannot write {p}: {e}"),
    }
}

struct EditResult {
    text: String,
    line: usize,
    count: usize,
    fuzzy: bool,
}

/// Одна заміна: спершу точно, потім без урахування відступів і пробілів у кінці рядків.
fn apply_edit(s: &str, old: &str, new: &str, all: bool) -> Result<EditResult, String> {
    if old.is_empty() {
        return Err("old_text is empty; use write to create files".into());
    }
    // файли з CRLF: модель зазвичай шле LF
    let crlf = s.contains("\r\n");
    let (old_n, new_n) = if crlf && !old.contains("\r\n") {
        (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"))
    } else {
        (old.to_string(), new.to_string())
    };
    let count = s.matches(&old_n).count();
    if count > 1 && !all {
        return Err(format!("old_text occurs {count} times; add surrounding lines or set replace_all=true"));
    }
    if count >= 1 {
        let line = s[..s.find(&old_n).unwrap_or(0)].matches('\n').count() + 1;
        let text = if all { s.replace(&old_n, &new_n) } else { s.replacen(&old_n, &new_n, 1) };
        return Ok(EditResult { text, line, count: if all { count } else { 1 }, fuzzy: false });
    }
    fuzzy_edit(s, old, new, crlf).ok_or_else(|| format!("old_text not found.{}", closest_hint(s, old)))
}

/// Пошук блоку рядків, рівних old_text після trim; новий текст отримує відступ знайденого блоку.
fn fuzzy_edit(s: &str, old: &str, new: &str, crlf: bool) -> Option<EditResult> {
    let norm = |l: &str| l.trim().to_string();
    let old_lines: Vec<&str> = old.trim_matches('\n').lines().collect();
    let want: Vec<String> = old_lines.iter().map(|l| norm(l)).collect();
    if want.iter().all(|l| l.is_empty()) {
        return None;
    }
    let lines: Vec<&str> = s.split('\n').collect();
    let n = want.len();
    let hits: Vec<usize> = (0..lines.len().saturating_sub(n - 1)).filter(|&i| (0..n).all(|k| norm(lines[i + k]) == want[k])).collect();
    if hits.len() != 1 {
        return None;
    }
    let i = hits[0];
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let file_ind = &lines[i][..indent_of(lines[i])];
    let old_ind = indent_of(old_lines[0]);
    // відступ моделі → справжній відступ файлу (табуляції, інша ширина) за парами рядків блоку
    let mut levels: Vec<(usize, &str)> = vec![(old_ind, file_ind)];
    for (o, f) in old_lines.iter().zip(&lines[i..i + n]) {
        if !o.trim().is_empty() && !levels.iter().any(|(k, _)| *k == indent_of(o)) {
            levels.push((indent_of(o), &f[..indent_of(f)]));
        }
    }
    levels.sort();
    let tabs = lines[i..i + n].iter().any(|l| l.starts_with('\t'));
    // крок відступу моделі — для рівнів, яких у старому блоці не було
    let unit = levels.windows(2).map(|w| w[1].0 - w[0].0).filter(|d| *d > 0).min().unwrap_or(4);
    let eol = if crlf { "\r" } else { "" };
    let mut repl: Vec<String> = new
        .trim_matches('\n')
        .lines()
        .map(|l| {
            let l = l.trim_end_matches('\r');
            if l.trim().is_empty() {
                eol.to_string()
            } else {
                // зберегти відносний відступ рядка всередині блоку
                let ind = indent_of(l);
                let (base, ind_str) = levels.iter().rev().find(|(k, _)| *k <= ind).copied().unwrap_or((old_ind, file_ind));
                let extra = ind - base.min(ind);
                let pad = if tabs { "\t".repeat(extra.div_ceil(unit)) } else { " ".repeat(extra) };
                format!("{ind_str}{pad}{}{eol}", l.trim_start())
            }
        })
        .collect();
    // останній рядок файлу без переводу рядка: не лишати зайвий \r у кінці
    if !lines[i + n - 1].ends_with('\r') {
        if let Some(last) = repl.last_mut() {
            if last.ends_with('\r') {
                last.pop();
            }
        }
    }
    let mut out: Vec<String> = lines[..i].iter().map(|x| x.to_string()).collect();
    out.extend(repl);
    out.extend(lines[i + n..].iter().map(|x| x.to_string()));
    Some(EditResult { text: out.join("\n"), line: i + 1, count: 1, fuzzy: true })
}

/// Канонічна назва вбудованого тула (малі моделі вигадують синоніми).
pub fn canonical_name(name: &str) -> &str {
    match name.trim().to_ascii_lowercase().as_str() {
        "bash" | "shell" | "run" | "execute" | "exec" | "cmd" | "terminal" | "run_command" | "run_shell" | "powershell" => "bash",
        "read" | "read_file" | "cat" | "view" | "open" | "view_file" => "read",
        "write" | "write_file" | "create_file" | "save" | "save_file" => "write",
        "edit" | "edit_file" | "str_replace" | "replace" | "multi_edit" | "multiedit" | "apply_edit" | "str_replace_editor" => "edit",
        "ls" | "list" | "list_dir" | "list_files" | "dir" | "list_directory" => "ls",
        "grep" | "search" | "find" | "grep_search" | "search_files" | "ripgrep" | "rg" => "grep",
        "fetch" | "web_fetch" | "http_get" | "curl" => "fetch",
        "todo" | "todos" | "todo_write" | "todowrite" | "plan" | "update_plan" => "todo",
        _ => name,
    }
}

/// Розібрати аргументи тула поблажливо: ```-обгортки, зайві коми, текст навколо JSON, подвійне кодування.
pub fn parse_args(raw: &str) -> Result<Value, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(serde_json::json!({}));
    }
    let first_err = match serde_json::from_str::<Value>(t) {
        Ok(Value::String(inner)) => return parse_args(&inner),
        Ok(v) => return Ok(v),
        Err(e) => e.to_string(),
    };
    let body = match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if b > a => &t[a..=b],
        _ => return Err(first_err),
    };
    serde_json::from_str::<Value>(&strip_trailing_commas(body)).map_err(|_| first_err)
}

/// Прибрати коми перед } і ] поза рядками.
fn strip_trailing_commas(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let (mut in_str, mut esc) = (false, false);
    for (i, &c) in chars.iter().enumerate() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
        }
        if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// Виклики тулів, які модель написала текстом (`<tool_call>{"name":..,"arguments":..}</tool_call>`),
/// коли сервер не розпарсив їх сам. Повертає (текст без викликів, [(name, arguments_json)]).
pub fn extract_text_calls(content: &str) -> Option<(String, Vec<(String, String)>)> {
    let mut rest = content;
    let mut clean = String::new();
    let mut calls = Vec::new();
    while let Some(a) = rest.find("<tool_call>") {
        clean.push_str(&rest[..a]);
        let after = &rest[a + "<tool_call>".len()..];
        let (inner, tail) = match after.find("</tool_call>") {
            Some(b) => (&after[..b], &after[b + "</tool_call>".len()..]),
            None => (after, ""),
        };
        if let Ok(v) = parse_args(inner) {
            if let Some(name) = v.get("name").and_then(|n| n.as_str()) {
                let args = v.get("arguments").or_else(|| v.get("parameters")).cloned().unwrap_or(serde_json::json!({}));
                let args = match args {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                calls.push((name.to_string(), args));
            }
        }
        rest = tail;
    }
    clean.push_str(rest);
    if calls.is_empty() {
        None
    } else {
        Some((clean.trim().to_string(), calls))
    }
}

/// Підказка, де схожий фрагмент (часта помилка малих моделей — відступи).
fn closest_hint(s: &str, old: &str) -> String {
    let Some(first) = old.lines().map(str::trim).find(|l| l.len() >= 4) else {
        return String::new();
    };
    let hits: Vec<String> = s
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(first))
        .take(3)
        .map(|(i, _)| (i + 1).to_string())
        .collect();
    if hits.is_empty() {
        " Re-read the file before editing.".into()
    } else {
        format!(" Similar text at line(s) {} — whitespace may differ; re-read those lines.", hits.join(", "))
    }
}

// --- ls -----------------------------------------------------------------
fn run_ls(args: &Value, ctx: &ToolCtx) -> String {
    let p = str_arg(args, "path").unwrap_or(".");
    let root = resolve(ctx.cwd, p);
    let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut out = Vec::new();
    let mut stack = vec![(root.clone(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if depth == 0 => return format!("ERROR: {p}: {e}"),
            Err(_) => continue,
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if out.len() >= 400 {
                break;
            }
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                out.push(format!("{}/", rel(&root, &path)));
                if recursive && depth < 4 && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((path, depth + 1));
                }
            } else {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(format!("{} ({})", rel(&root, &path), human(size)));
            }
        }
    }
    if out.is_empty() {
        return "(empty)".into();
    }
    out.sort();
    cap_head(out.join("\n"), "")
}

fn human(b: u64) -> String {
    match b {
        0..=1023 => format!("{b}B"),
        1024..=1_048_575 => format!("{:.1}K", b as f64 / 1024.0),
        _ => format!("{:.1}M", b as f64 / 1_048_576.0),
    }
}

// --- grep ---------------------------------------------------------------
fn run_grep(args: &Value, ctx: &ToolCtx) -> String {
    let pattern = match str_arg(args, "pattern") {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => return "ERROR: empty pattern".into(),
        Err(e) => return e,
    };
    let icase = args.get("ignore_case").and_then(|v| v.as_bool()).unwrap_or(false);
    let ext = str_arg(args, "ext").ok().map(|e| e.trim_start_matches('.').to_lowercase());
    let needle = if icase { pattern.to_lowercase() } else { pattern.to_string() };
    let root = resolve(ctx.cwd, str_arg(args, "path").unwrap_or("."));
    let mut hits = Vec::new();
    let mut files = 0;
    let mut stack = vec![root.clone()];
    if root.is_file() {
        stack.clear();
    }
    let check = |path: &Path, hits: &mut Vec<String>| {
        let Ok(meta) = fs::metadata(path) else { return };
        if meta.len() > 1_500_000 {
            return;
        }
        let Ok(bytes) = fs::read(path) else { return };
        if bytes.iter().take(2048).any(|&b| b == 0) {
            return;
        }
        let s = String::from_utf8_lossy(&bytes);
        for (i, line) in s.lines().enumerate() {
            let hay = if icase { line.to_lowercase() } else { line.to_string() };
            if hay.contains(&needle) {
                let l: String = line.trim().chars().take(200).collect();
                hits.push(format!("{}:{}: {}", rel(ctx.cwd, path), i + 1, l));
                if hits.len() >= 100 {
                    return;
                }
            }
        }
    };
    if root.is_file() {
        check(&root, &mut hits);
    }
    const MAX_FILES: usize = 20_000;
    let mut truncated = false;
    while let Some(dir) = stack.pop() {
        if hits.len() >= 100 || ctx.cancel.load(Ordering::Relaxed) {
            break;
        }
        if files >= MAX_FILES {
            truncated = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                // службові теки проєкту (скайли, команди) — шукаємо, як і list_files у project.rs
                if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') || matches!(name.as_str(), ".damask" | ".mk" | ".github") {
                    stack.push(path);
                }
            } else {
                if let Some(ext) = &ext {
                    let e = path.extension().map(|e| e.to_string_lossy().to_lowercase());
                    if e.as_deref() != Some(ext.as_str()) {
                        continue;
                    }
                }
                files += 1;
                check(&path, &mut hits);
                if hits.len() >= 100 {
                    break;
                }
            }
        }
    }
    let cut = if truncated { format!("\n…[stopped after {MAX_FILES} files; narrow the path or glob]") } else { String::new() };
    if hits.is_empty() {
        format!("no matches for '{pattern}' ({files} files searched){cut}")
    } else {
        let more = if hits.len() >= 100 { "\n…[100 match limit; narrow the search]".to_string() } else { cut };
        cap_head(hits.join("\n") + &more, "")
    }
}

// --- fetch (опційно) ----------------------------------------------------
fn run_fetch(args: &Value) -> String {
    let url = match str_arg(args, "url") {
        Ok(u) if u.starts_with("http://") || u.starts_with("https://") => u,
        Ok(_) => return "ERROR: url must start with http:// or https://".into(),
        Err(e) => return e,
    };
    let resp = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent("damask-harness/1.0")
        .build()
        .get(url)
        .call();
    match resp {
        Err(e) => format!("ERROR: fetch {url}: {e}"),
        Ok(r) => {
            let mut bytes = Vec::new();
            if let Err(e) = r.into_reader().take(2_000_000).read_to_end(&mut bytes) {
                if bytes.is_empty() {
                    return format!("ERROR: fetch {url}: {e}");
                }
            }
            // не-UTF-8 сторінки й обрізання посеред символу не дають порожнього тексту
            let body = String::from_utf8_lossy(&bytes);
            cap_head(html_to_text(&body), "")
        }
    }
}

/// Грубе HTML → текст (без script/style), стиснення пробілів.
pub fn html_to_text(html: &str) -> String {
    if !html.contains('<') {
        return html.to_string();
    }
    // ASCII-нижній регістр зберігає байтові зсуви (to_lowercase — ні)
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 3);
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            for tag in ["script", "style", "noscript", "svg"] {
                if lower[i + 1..].starts_with(tag) {
                    let close = format!("</{tag}");
                    i = lower[i..].find(&close).map(|j| i + j).unwrap_or(b.len());
                    break;
                }
            }
            match html[i..].find('>') {
                Some(j) => i += j + 1,
                None => break,
            }
            out.push(' ');
        } else {
            let next = html[i..].find('<').map(|j| i + j).unwrap_or(b.len());
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    let text = out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"");
    let mut res = String::new();
    for line in text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")) {
        if !line.is_empty() {
            res.push_str(&line);
            res.push('\n');
        }
    }
    res
}

/// Тули, яким у режимі Ask потрібне підтвердження.
pub fn needs_approval(name: &str) -> bool {
    matches!(name, "bash" | "write" | "edit" | "fetch")
}

pub fn is_builtin(name: &str) -> bool {
    matches!(name, "bash" | "read" | "write" | "edit" | "ls" | "grep" | "fetch")
}

/// Виконати вбудований тул. Повертає текст для message role=tool.
pub fn run(name: &str, args: &Value, ctx: &ToolCtx) -> String {
    match name {
        "bash" => run_bash(args, ctx),
        "read" => run_read(args, ctx),
        "write" => run_write(args, ctx),
        "edit" => run_edit(args, ctx),
        "ls" => run_ls(args, ctx),
        "grep" => run_grep(args, ctx),
        "fetch" => run_fetch(args),
        other => format!("ERROR: unknown tool '{other}'"),
    }
}

/// Короткий опис виклику для GUI (команда/шлях/патерн).
pub fn summarize_args(name: &str, args: &str) -> String {
    let v: Value = parse_args(args).unwrap_or(Value::Null);
    let pick = |k: &str| str_arg(&v, k).ok().map(String::from);
    let s = match canonical_name(name) {
        "bash" => pick("cmd").or_else(|| pick("command")),
        "read" | "write" | "edit" | "ls" => pick("path"),
        "grep" => pick("pattern").map(|p| format!("«{p}»{}", pick("path").map(|x| lf!(" in {x}", " у {x}")).unwrap_or_default())),
        "fetch" => pick("url"),
        "todo" => v.get("todos").and_then(|t| t.as_array()).map(|a| lf!("{} items", "{} пунктів", a.len())),
        _ => None,
    };
    s.unwrap_or_else(|| args.chars().take(120).collect())
}

/// Стислі JSON-схеми (англійською — менше токенів на кожен запит).
pub fn defs(web: bool) -> Vec<ToolDef> {
    let mut v = vec![
        ToolDef::new(
            "bash",
            "Run a Windows cmd.exe command in the project dir. Returns stdout/stderr/exit code.",
            json!({"type":"object","properties":{"cmd":{"type":"string"},"timeout":{"type":"integer","description":"seconds, default 120"}},"required":["cmd"]}),
        ),
        ToolDef::new(
            "read",
            "Read a text file with line numbers (default 400 lines) or view an image.",
            json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer"},"limit":{"type":"integer"}},"required":["path"]}),
        ),
        ToolDef::new(
            "write",
            "Create or overwrite a file (creates folders).",
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        ),
        ToolDef::new(
            "edit",
            "Replace old_text with new_text in a file (unique unless replace_all). For several changes pass edits=[{old_text,new_text}] — applied all-or-nothing.",
            json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"},"edits":{"type":"array","items":{"type":"object","properties":{"old_text":{"type":"string"},"new_text":{"type":"string"}},"required":["old_text","new_text"]}}},"required":["path"]}),
        ),
        ToolDef::new(
            "ls",
            "List a directory (recursive=true for a tree, skips build dirs).",
            json!({"type":"object","properties":{"path":{"type":"string"},"recursive":{"type":"boolean"}}}),
        ),
        ToolDef::new(
            "grep",
            "Find a substring in files recursively. Optional ext filter (e.g. \"rs\").",
            json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"ext":{"type":"string"},"ignore_case":{"type":"boolean"}},"required":["pattern"]}),
        ),
    ];
    if web {
        v.push(ToolDef::new(
            "fetch",
            "HTTP GET a URL and return its text (for checking docs/facts).",
            json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
        ));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_in(dir: &Path) -> (PathBuf, AtomicBool) {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).unwrap();
        (dir.to_path_buf(), AtomicBool::new(false))
    }

    #[test]
    fn write_read_edit_relative_to_cwd() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_rw"));
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("write", &json!({"path": "sub/a.txt", "content": "one\ntwo\nthree\ntwo"}), &ctx);
        assert!(r.starts_with("created"), "{r}");
        assert!(dir.join("sub/a.txt").exists());

        let r = run("read", &json!({"path": "sub/a.txt", "offset": 2, "limit": 1}), &ctx);
        assert!(r.contains("2| two") && r.contains("offset=3"), "{r}");

        let r = run("edit", &json!({"path": "sub/a.txt", "old_text": "two", "new_text": "2"}), &ctx);
        assert!(r.contains("occurs 2 times"), "{r}");
        let r = run("edit", &json!({"path": "sub/a.txt", "old_text": "two", "new_text": "2", "replace_all": true}), &ctx);
        assert!(r.contains("2 replacement"), "{r}");
        assert_eq!(fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "one\n2\nthree\n2");

        let r = run("edit", &json!({"path": "sub/a.txt", "old_text": "    three
    four", "new_text": "y"}), &ctx);
        assert!(r.contains("not found") && r.contains("line(s) 3"), "{r}");

        let r = run("ls", &json!({"recursive": true}), &ctx);
        assert!(r.contains("sub/a.txt"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn edit_fuzzy_indent_and_multi_edits() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_fuzzy"));
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        fs::write(dir.join("f.rs"), "fn a() {\n    let x = 1;\n    let y = 2;\n}\n").unwrap();
        // модель загубила відступи
        let out = run("edit", &json!({"path":"f.rs","old_text":"let x = 1;\nlet y = 2;","new_text":"let x = 10;\nlet y = 20;"}), &ctx);
        assert!(out.contains("ignoring indentation"), "{out}");
        assert_eq!(fs::read_to_string(dir.join("f.rs")).unwrap(), "fn a() {\n    let x = 10;\n    let y = 20;\n}\n");
        // кілька правок, одна невдала — файл не змінюється
        let bad = run("edit", &json!({"path":"f.rs","edits":[{"old_text":"x = 10","new_text":"x = 11"},{"old_text":"nope","new_text":"z"}]}), &ctx);
        assert!(bad.contains("No changes"), "{bad}");
        assert!(fs::read_to_string(dir.join("f.rs")).unwrap().contains("x = 10"));
        let ok = run("edit", &json!({"file_path":"f.rs","edits":[{"old_string":"x = 10","new_string":"x = 11"},{"old_text":"y = 20","new_text":"y = 21"}]}), &ctx);
        assert!(ok.starts_with("edited"), "{ok}");
        assert!(fs::read_to_string(dir.join("f.rs")).unwrap().contains("y = 21"));
    }

    #[test]
    fn lenient_args_names_and_text_calls() {
        assert_eq!(parse_args("```json\n{\"path\": \"a\",}\n```").unwrap()["path"], "a");
        assert_eq!(parse_args("\"{\\\"cmd\\\":\\\"dir\\\"}\"").unwrap()["cmd"], "dir");
        assert!(parse_args("not json").is_err());
        assert_eq!(canonical_name("read_file"), "read");
        assert_eq!(canonical_name("str_replace"), "edit");
        assert_eq!(canonical_name("my_mcp_tool"), "my_mcp_tool");
        let (clean, calls) = extract_text_calls("Дивлюсь.\n<tool_call>\n{\"name\": \"ls\", \"arguments\": {\"path\": \".\"}}\n</tool_call>").unwrap();
        assert_eq!(clean, "Дивлюсь.");
        assert_eq!(calls[0].0, "ls");
        assert!(calls[0].1.contains("\"path\""));
        assert!(extract_text_calls("звичайна відповідь").is_none());
    }

    #[test]
    fn edit_handles_crlf_files() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_crlf"));
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        fs::write(dir.join("w.txt"), "a\r\nb\r\nc\r\n").unwrap();
        let r = run("edit", &json!({"path": "w.txt", "old_text": "a\nb", "new_text": "A\nB"}), &ctx);
        assert!(r.starts_with("edited"), "{r}");
        assert_eq!(fs::read_to_string(dir.join("w.txt")).unwrap(), "A\r\nB\r\nc\r\n");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bash_runs_in_cwd_and_reports_exit() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_bash"));
        fs::write(dir.join("marker.txt"), "x").unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("bash", &json!({"cmd": "dir /b"}), &ctx);
        assert!(r.contains("marker.txt"), "{r}");
        let r = run("bash", &json!({"cmd": "echo привет"}), &ctx);
        assert!(r.contains("привет"), "OEM-вивід cmd має декодуватись: {r}");
        fs::write(dir.join("u.txt"), "український текст").unwrap();
        let r = run("bash", &json!({"cmd": "type u.txt"}), &ctx);
        assert!(r.contains("український текст"), "UTF-8 файл: {r}");
        let r = run("bash", &json!({"cmd": "exit 3"}), &ctx);
        assert!(r.contains("[exit 3]"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bash_timeout_kills_process() {
        let cancel = AtomicBool::new(false);
        let t = Instant::now();
        let r = run_shell("ping -n 20 127.0.0.1", &std::env::temp_dir(), Duration::from_secs(1), &cancel);
        assert!(r.contains("TIMEOUT"), "{r}");
        assert!(t.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn bash_background_process_does_not_hang() {
        // онук успадковує пайп і живе ~6 с; cmd завершується одразу
        let cancel = AtomicBool::new(false);
        let t = Instant::now();
        let r = run_shell("echo started & start /b ping -n 7 127.0.0.1 >nul", &std::env::temp_dir(), Duration::from_secs(60), &cancel);
        assert!(r.contains("started"), "{r}");
        assert!(t.elapsed() < Duration::from_secs(4), "bash чекав фоновий процес: {:?}", t.elapsed());
    }

    #[test]
    fn grep_finds_and_filters() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_grep"));
        fs::write(dir.join("x.rs"), "aaa\nNeedle here\n").unwrap();
        fs::write(dir.join("y.txt"), "needle\n").unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("grep", &json!({"pattern": "needle", "ignore_case": true, "ext": "rs"}), &ctx);
        assert!(r.contains("x.rs:2") && !r.contains("y.txt"), "{r}");
        let r = run("grep", &json!({"pattern": "zzz"}), &ctx);
        assert!(r.contains("no matches"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn grep_searches_project_dot_dirs() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_grep_dot"));
        fs::create_dir_all(dir.join(".damask/commands")).unwrap();
        fs::create_dir_all(dir.join(".hidden")).unwrap();
        fs::write(dir.join(".damask/commands/review.md"), "needle\n").unwrap();
        fs::write(dir.join(".hidden/x.txt"), "needle\n").unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("grep", &json!({"pattern": "needle"}), &ctx);
        assert!(r.contains(".damask/commands/review.md:1") && !r.contains(".hidden"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn multiline_bash_runs_every_line() {
        assert_eq!(join_cmd_lines("echo one"), "echo one");
        assert_eq!(join_cmd_lines("cd sub\r\n\r\nrem note\n:: note\nnpm test\n"), "cd sub & npm test");
        assert_eq!(join_cmd_lines("if 1==1 (\n  echo a\n  echo b\n) else (\n  echo c\n)"), "if 1==1 ( echo a & echo b ) else ( echo c )");
        assert_eq!(join_cmd_lines("echo a ^\n b\nx &&\ny"), "echo a b & x && y");
        let cancel = AtomicBool::new(false);
        let r = run_shell("echo one\necho two\nif 1==1 (\n  echo three\n)\nexit 2", &std::env::temp_dir(), Duration::from_secs(30), &cancel);
        assert!(r.contains("one") && r.contains("two") && r.contains("three") && r.contains("[exit 2]"), "{r}");
    }

    #[test]
    fn edit_reports_correct_line() {
        assert_eq!(apply_edit("a\nb\nc\n", "b", "B", false).unwrap().line, 2);
        assert_eq!(apply_edit("a\nb\nc\n", "a", "A", false).unwrap().line, 1);
        assert_eq!(apply_edit("a\nxb\n", "b", "B", false).unwrap().line, 2);
    }

    #[test]
    fn fuzzy_edit_keeps_tabs_and_crlf_eof() {
        // Makefile: рецепт з табуляцією, модель шле пробіли
        let r = apply_edit("all:\n\techo hi\n", "all:\n    echo hi", "all:\n    echo bye\n    echo done", false).unwrap();
        assert!(r.fuzzy);
        assert_eq!(r.text, "all:\n\techo bye\n\techo done\n");
        // Python з табами: новий глибший рівень теж табом
        let r = apply_edit("def f():\n\tif x:\n\t\treturn 1\n", "  if x:\n    return 1", "  if x:\n    if y:\n      return 2", false).unwrap();
        assert_eq!(r.text, "def f():\n\tif x:\n\t\tif y:\n\t\t\treturn 2\n");
        // CRLF без фінального переводу рядка: без зайвого \r у кінці
        let r = apply_edit("a\r\n  b\r\n  c", "b\nc", "B\nC", false).unwrap();
        assert_eq!(r.text, "a\r\n  B\r\n  C");
        let r = apply_edit("a\r\n  b\r\n  c\r\n", "b\nc", "B\nC", false).unwrap();
        assert_eq!(r.text, "a\r\n  B\r\n  C\r\n");
    }

    #[test]
    fn caps_keep_head_and_tail() {
        let s = format!("START{}END", "x".repeat(20000));
        let c = cap_head_tail(s);
        assert!(c.starts_with("START") && c.ends_with("END") && c.len() < OUT_CAP + 100);
        let h = cap_head("я".repeat(5000), "");
        assert!(h.contains("обрізано"));
    }

    #[test]
    fn html_is_stripped() {
        let t = html_to_text("<html><script>var a=1;</script><p>Hello &amp; <b>world</b></p></html>");
        assert!(t.contains("Hello & world") && !t.contains("var a"), "{t}");
    }

    #[test]
    fn defs_are_compact_objects() {
        let all = defs(true);
        assert_eq!(all.len(), 7);
        let total: usize = all.iter().map(|d| serde_json::to_string(d).unwrap().len()).sum();
        assert!(total < 2600, "схеми тулів мають бути стислими: {total}");
        assert_eq!(defs(false).len(), 6);
    }
}
