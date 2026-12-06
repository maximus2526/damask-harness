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

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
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
    // raw_arg — без зайвого екранування лапок; /S знімає лише зовнішні лапки
    c.arg("/D").arg("/S").arg("/C").raw_arg(format!("\"{cmd}\""));
    c.creation_flags(CREATE_NO_WINDOW);
    // Python та інші — UTF-8 у пайп
    c.env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1");
    c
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

// --- edit (точна заміна) ------------------------------------------------
fn run_edit(args: &Value, ctx: &ToolCtx) -> String {
    let (p, old, new) = match (str_arg(args, "path"), str_arg(args, "old_text"), str_arg(args, "new_text")) {
        (Ok(p), Ok(o), Ok(n)) => (p, o, n),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return e,
    };
    if old.is_empty() {
        return "ERROR: old_text is empty; use write to create files".into();
    }
    let all = args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
    let path = resolve(ctx.cwd, p);
    let s = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => return format!("ERROR: cannot read {p}: {e}"),
    };
    // файли з CRLF: модель зазвичай шле LF
    let crlf = s.contains("\r\n");
    let (old_n, new_n) = if crlf && !old.contains("\r\n") {
        (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"))
    } else {
        (old.to_string(), new.to_string())
    };
    let count = s.matches(&old_n).count();
    if count == 0 {
        return format!("ERROR: old_text not found in {p}.{}", closest_hint(&s, old));
    }
    if count > 1 && !all {
        return format!("ERROR: old_text occurs {count} times in {p}; add surrounding lines or set replace_all=true");
    }
    let line = s[..s.find(&old_n).unwrap_or(0)].lines().count().max(1);
    let updated = if all { s.replace(&old_n, &new_n) } else { s.replacen(&old_n, &new_n, 1) };
    match fs::write(&path, &updated) {
        Ok(_) => format!("edited {p}: {} replacement(s) at line {line}", if all { count } else { 1 }),
        Err(e) => format!("ERROR: cannot write {p}: {e}"),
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
                if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') || name == ".mk" {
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
        .user_agent("mk-harness/1.0")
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
    let v: Value = serde_json::from_str(args).unwrap_or(Value::Null);
    let pick = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
    let s = match name {
        "bash" => pick("cmd").or_else(|| pick("command")),
        "read" | "write" | "edit" | "ls" => pick("path"),
        "grep" => pick("pattern").map(|p| format!("«{p}»{}", pick("path").map(|x| format!(" у {x}")).unwrap_or_default())),
        "fetch" => pick("url"),
        "todo" => v.get("todos").and_then(|t| t.as_array()).map(|a| format!("{} пунктів", a.len())),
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
            "Replace exact old_text with new_text in a file. old_text must be unique unless replace_all.",
            json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_text","new_text"]}),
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
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel };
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
    fn edit_handles_crlf_files() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_crlf"));
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel };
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
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel };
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
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel };
        let r = run("grep", &json!({"pattern": "needle", "ignore_case": true, "ext": "rs"}), &ctx);
        assert!(r.contains("x.rs:2") && !r.contains("y.txt"), "{r}");
        let r = run("grep", &json!({"pattern": "zzz"}), &ctx);
        assert!(r.contains("no matches"), "{r}");
        fs::remove_dir_all(&dir).ok();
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
