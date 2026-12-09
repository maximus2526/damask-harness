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
const SKIP_DIRS: [&str; 13] = [
    "target", ".git", "node_modules", ".venv", "__pycache__", "dist",
    "build", "out", "bin", "obj", ".vs", ".next", ".turbo",
];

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

/// Видалити ANSI escape-послідовності (CSI, OSC, одиночні ESC) та згорнути `\r`-перезаписи.
pub fn strip_ansi(s: &str) -> String {
    let mut clean = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    let mut chunk_start = 0;
    while i < b.len() {
        if b[i] == 0x1B {
            clean.push_str(&s[chunk_start..i]);
            i += 1;
            if i < b.len() {
                if b[i] == b'[' {
                    // CSI: ESC [ ... final byte 0x40..=0x7E
                    i += 1;
                    while i < b.len() {
                        let c = b[i];
                        i += 1;
                        if (0x40..=0x7E).contains(&c) {
                            break;
                        }
                    }
                } else if b[i] == b']' {
                    // OSC: ESC ] ... BEL (0x07) або ST (ESC \)
                    i += 1;
                    while i < b.len() {
                        if b[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if b[i] == 0x1B && i + 1 < b.len() && b[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                } else {
                    let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    i += ch_len;
                }
            }
            while i < b.len() && !s.is_char_boundary(i) {
                i += 1;
            }
            chunk_start = i;
        } else {
            i += 1;
        }
    }
    clean.push_str(&s[chunk_start..]);

    let normalized = clean.replace("\r\n", "\n");
    let mut out = String::with_capacity(normalized.len());
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line.rsplit('\r').next().unwrap_or(""));
    }
    out
}

// --- bash (cmd.exe / powershell) ----------------------------------------
fn run_bash(args: &Value, ctx: &ToolCtx) -> String {
    let cmd = match str_arg(args, "cmd").or_else(|_| str_arg(args, "command")) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let has_explicit_cmd = args.get("cmd").is_some()
        || args.get("command").is_some()
        || args.get("script").is_some();
    let shell = if has_explicit_cmd {
        args.get("shell").and_then(|v| v.as_str()).unwrap_or("cmd")
    } else {
        "cmd"
    };
    let timeout = args.get("timeout").and_then(|v| v.as_u64()).unwrap_or(120).clamp(1, 1800);
    run_shell_with(cmd, shell, ctx.cwd, Duration::from_secs(timeout), ctx.cancel)
}

/// Запуск команди з таймаутом і скасуванням (вбиває все дерево процесів).
pub fn run_shell(cmd: &str, cwd: &Path, timeout: Duration, cancel: &AtomicBool) -> String {
    run_shell_with(cmd, "cmd", cwd, timeout, cancel)
}

fn run_shell_with(cmd: &str, shell: &str, cwd: &Path, timeout: Duration, cancel: &AtomicBool) -> String {
    let mut c = match shell_command(cmd, shell) {
        Ok(c) => c,
        Err(e) => return e,
    };
    c.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("CARGO_TERM_COLOR", "never")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1");
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return format!("ERROR: cannot start shell: {e}"),
    };
    #[cfg(windows)]
    let job = {
        use std::os::windows::io::AsRawHandle;
        win_job::JobGuard::attach(child.as_raw_handle())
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
    #[cfg(windows)]
    if let (Some(_), Some(job)) = (status, job) {
        job.release();
    }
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
    let failed = if let Some(st) = status {
        if !st.success() {
            text.push_str(&format!("\n[exit {}]", st.code().unwrap_or(-1)));
            true
        } else {
            false
        }
    } else {
        false
    };
    text.push_str(&note);
    let mut text = strip_ansi(&text);
    append_posix_hint_if_needed(cmd, shell, failed, &mut text);
    if text.trim().is_empty() {
        "(no output, exit 0)".into()
    } else {
        cap_head_tail(text)
    }
}

fn append_posix_hint_if_needed(cmd: &str, shell: &str, failed: bool, text: &mut String) {
    if !failed || !shell.trim().eq_ignore_ascii_case("cmd") {
        return;
    }
    let trimmed = cmd.trim_start();
    const POSIX_CMDS: [&str; 8] = ["ls ", "cat ", "grep ", "head ", "tail ", "rm ", "sed ", "awk "];
    let is_posix = POSIX_CMDS.iter().any(|p| trimmed.starts_with(p) || trimmed == p.trim_end());
    if is_posix && text.to_ascii_lowercase().contains("not recognized") {
        text.push_str("\n[hint: use built-in read/grep/ls/glob tools or pass shell=\"powershell\"]");
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn base64_utf16le(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3F) as usize] as char } else { '=' });
    }
    out
}

#[cfg_attr(not(windows), allow(dead_code))]
fn ps_encoded_command(cmd: &str) -> String {
    let script = format!(
        "$OutputEncoding = [Text.UTF8Encoding]::new($false); [Console]::OutputEncoding = $OutputEncoding; {cmd}"
    );
    base64_utf16le(&script)
}

#[cfg(windows)]
mod win_job {
    use std::ffi::c_void;

    pub type Handle = *mut c_void;

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(lp_job_attributes: *const c_void, lp_name: *const u16) -> Handle;
        fn SetInformationJobObject(
            h_job: Handle,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: Handle, h_process: Handle) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        #[allow(dead_code)]
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> Handle;
    }

    pub struct JobGuard(Handle);

    impl JobGuard {
        pub fn attach(process: Handle) -> Option<Self> {
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut info: JobObjectExtendedLimitInformation = std::mem::zeroed();
                info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const JobObjectExtendedLimitInformation).cast(),
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                );
                if ok == 0 || AssignProcessToJobObject(job, process) == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        /// Команда завершилась сама: зняти KILL_ON_JOB_CLOSE, щоб запущене через `start`
        /// (сервери, вотчери) жило далі. Без виклику Drop вбиває все дерево (таймаут/скасування).
        pub fn release(self) {
            unsafe {
                let info: JobObjectExtendedLimitInformation = std::mem::zeroed();
                SetInformationJobObject(
                    self.0,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const JobObjectExtendedLimitInformation).cast(),
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                );
            }
        }
    }

    impl Drop for JobGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }
}

#[cfg(windows)]
fn shell_command(cmd: &str, shell: &str) -> Result<Command, String> {
    use std::os::windows::process::CommandExt;
    match shell.trim().to_ascii_lowercase().as_str() {
        "" | "cmd" => {
            let mut c = Command::new("cmd.exe");
            // cmd /C виконує лише перший рядок — багаторядковий скрипт зшиваємо в один
            let cmd = join_cmd_lines(cmd);
            // raw_arg — без зайвого екранування лапок; /S знімає лише зовнішні лапки
            c.arg("/D").arg("/S").arg("/C").raw_arg(format!("\"{cmd}\""));
            c.creation_flags(CREATE_NO_WINDOW);
            Ok(c)
        }
        "powershell" | "pwsh" => {
            let mut c = Command::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &ps_encoded_command(cmd),
            ]);
            c.creation_flags(CREATE_NO_WINDOW);
            Ok(c)
        }
        other => Err(format!("ERROR: unsupported shell '{other}' (use \"cmd\" or \"powershell\")")),
    }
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
fn shell_command(cmd: &str, shell: &str) -> Result<Command, String> {
    match shell.trim().to_ascii_lowercase().as_str() {
        "" | "cmd" | "sh" | "bash" => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(cmd);
            Ok(c)
        }
        other => Err(format!("ERROR: shell '{other}' is only supported on Windows")),
    }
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

fn parse_edit_pairs(arr: &[Value]) -> Result<Vec<(String, String)>, String> {
    let mut pairs = Vec::with_capacity(arr.len());
    for (i, e) in arr.iter().enumerate() {
        match (str_arg(e, "old_text"), str_arg(e, "new_text")) {
            (Ok(o), Ok(n)) => pairs.push((o.to_string(), n.to_string())),
            _ => return Err(format!("ERROR: edit #{} needs old_text and new_text", i + 1)),
        }
    }
    Ok(pairs)
}

// --- edit (заміна; терпить розбіжності у відступах; кілька правок за раз) ----
fn run_edit(args: &Value, ctx: &ToolCtx) -> String {
    let p = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let all = args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
    // список правок: edits=[{old_text,new_text}] або одна пара
    let pairs: Vec<(String, String)> = if let Some(arr) = args.get("edits").and_then(|v| v.as_array()) {
        match parse_edit_pairs(arr) {
            Ok(p) => p,
            Err(e) => return e,
        }
    } else {
        match (str_arg(args, "old_text"), str_arg(args, "new_text")) {
            (Ok(o), Ok(n)) => vec![(o.to_string(), n.to_string())],
            (Err(e), _) | (_, Err(e)) => return e,
        }
    };
    let path = resolve(ctx.cwd, p);
    let orig = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => return format!("ERROR: cannot read {p}: {e}"),
    };
    let mut s = orig.clone();
    let mut notes: Vec<String> = Vec::new();
    let mut first_line = 0usize;
    for (k, (old, new)) in pairs.iter().enumerate() {
        let tag = if pairs.len() > 1 { format!("edit {}: ", k + 1) } else { String::new() };
        match apply_edit(&s, old, new, all) {
            Ok(r) => {
                if first_line == 0 {
                    first_line = r.line;
                }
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
        Ok(_) => {
            let lines: Vec<&str> = s.lines().collect();
            let snippet = if !lines.is_empty() && first_line > 0 {
                let idx = (first_line - 1).min(lines.len() - 1);
                let start = idx.saturating_sub(1);
                let end = (start + 5).min(lines.len());
                let ctx_lines: Vec<String> = lines[start..end]
                    .iter()
                    .enumerate()
                    .map(|(i, l)| format!("{}| {}", start + i + 1, l))
                    .collect();
                format!("\n{}", ctx_lines.join("\n"))
            } else {
                String::new()
            };
            format!("edited {p}: {}{snippet}", notes.join("; "))
        }
        Err(e) => format!("ERROR: cannot write {p}: {e}"),
    }
}

fn run_multi_edit(args: &Value, ctx: &ToolCtx) -> String {
    let p = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let arr = match args.get("edits").and_then(|v| v.as_array()) {
        Some(a) if !a.is_empty() => a,
        Some(_) => return "ERROR: 'edits' array must not be empty".into(),
        None => return "ERROR: argument 'edits' is missing or not an array".into(),
    };
    let pairs = match parse_edit_pairs(arr) {
        Ok(pairs) => pairs,
        Err(e) => return e,
    };
    let full = resolve(ctx.cwd, p);
    let orig = match fs::read_to_string(&full) {
        Ok(s) => s,
        Err(e) => return format!("ERROR: cannot read {p}: {e}"),
    };
    let mut buf = orig.clone();
    let mut lines = Vec::with_capacity(pairs.len());
    for (i, (old, new)) in pairs.iter().enumerate() {
        let idx = i + 1;
        match apply_edit_inner(&buf, old, new, false, false) {
            Ok(r) => {
                lines.push(r.line.to_string());
                buf = r.text;
            }
            Err(e) => return format!("ERROR: edit #{idx} {e} in {p}. No changes were made."),
        }
    }
    if buf == orig {
        return format!("ERROR: multi_edit left {p} unchanged (new_text equals old_text)");
    }
    ctx.snapshot(&full);
    if let Err(e) = fs::write(&full, &buf) {
        return format!("ERROR: cannot write {p}: {e}");
    }
    // рядок кожної правки — у тексті після попередніх правок
    format!("OK: applied {} edit(s) to {} at line(s) {}", pairs.len(), rel(ctx.cwd, &full), lines.join(", "))
}

struct EditResult {
    text: String,
    line: usize,
    count: usize,
    fuzzy: bool,
}

fn normalize_edit_eol(s: &str, old: &str, new: &str) -> (String, String, bool) {
    // файли з CRLF: модель зазвичай шле LF
    let crlf = s.contains("\r\n");
    if crlf && !old.contains("\r\n") {
        (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"), crlf)
    } else {
        (old.to_string(), new.to_string(), crlf)
    }
}

fn apply_edit_inner(s: &str, old: &str, new: &str, all: bool, allow_fuzzy: bool) -> Result<EditResult, String> {
    if old.is_empty() {
        return Err("old_text is empty; use write to create files".into());
    }
    let (old_n, new_n, crlf) = normalize_edit_eol(s, old, new);
    let count = s.matches(&old_n).count();
    if count > 1 && !all {
        return Err(if allow_fuzzy {
            format!("old_text occurs {count} times; add surrounding lines or set replace_all=true")
        } else {
            format!("old_text matched {count} times; add surrounding lines to make it unique")
        });
    }
    if count >= 1 {
        let line = s[..s.find(&old_n).unwrap_or(0)].matches('\n').count() + 1;
        let text = if all { s.replace(&old_n, &new_n) } else { s.replacen(&old_n, &new_n, 1) };
        return Ok(EditResult { text, line, count: if all { count } else { 1 }, fuzzy: false });
    }
    if allow_fuzzy {
        if let Some(res) = fuzzy_edit(s, old, new, crlf) {
            return Ok(res);
        }
    }
    Err(format!("old_text not found.{}", closest_hint(s, old)))
}

/// Одна заміна: спершу точно, потім без урахування відступів і пробілів у кінці рядків.
fn apply_edit(s: &str, old: &str, new: &str, all: bool) -> Result<EditResult, String> {
    apply_edit_inner(s, old, new, all, true)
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
        "edit" | "edit_file" | "str_replace" | "replace" | "apply_edit" | "str_replace_editor" => "edit",
        "multi_edit" | "multiedit" => "multi_edit",
        "ls" | "list" | "list_dir" | "list_files" | "dir" | "list_directory" => "ls",
        "grep" | "search" | "find" | "grep_search" | "search_files" | "ripgrep" | "rg" => "grep",
        "glob" | "find_files" | "search_files_glob" => "glob",
        "screenshot" | "take_screenshot" | "capture_screen" => "screenshot",
        "show_image" | "display_image" | "send_image" => "show_image",
        "fetch" | "web_fetch" | "http_get" | "curl" => "fetch",
        "web_search" | "search_web" | "websearch" | "ddg_search" => "web_search",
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

// --- grep & glob --------------------------------------------------------
/// Символьне посилання чи junction на теку: не заходимо (цикли, вихід за межі проєкту).
fn is_dir_link(entry: &fs::DirEntry) -> bool {
    entry.file_type().map(|t| t.is_symlink()).unwrap_or(false)
}

fn should_visit_dir(name: &str) -> bool {
    (!SKIP_DIRS.contains(&name) && !name.starts_with('.')) || matches!(name, ".damask" | ".mk" | ".github")
}

fn seg_match(pat: &str, txt: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = txt.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat = pattern.trim().replace('\\', "/");
    let pat = pat.strip_prefix("./").unwrap_or(&pat);
    let txt = path.replace('\\', "/");
    let txt = txt.strip_prefix("./").unwrap_or(&txt);

    let p_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    let t_segs: Vec<&str> = txt.split('/').filter(|s| !s.is_empty()).collect();

    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t_segs.len() {
        if pi < p_segs.len() && p_segs[pi] == "**" {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p_segs.len() && seg_match(p_segs[pi], t_segs[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p_segs.len() && p_segs[pi] == "**" {
        pi += 1;
    }
    pi == p_segs.len()
}

fn glob_matches_file(glob: &str, rel_path: &str, file_name: &str) -> bool {
    glob_match(glob, rel_path) || (!glob.contains('/') && glob_match(glob, file_name))
}

fn split_rg_prefix(l: &str) -> Option<(&str, char, &str, &str)> {
    let start = if l.as_bytes().get(1) == Some(&b':') { 2 } else { 0 };
    for (i, ch) in l[start..].char_indices() {
        let idx = start + i;
        if ch == ':' || ch == '-' {
            let after = &l[idx + 1..];
            if let Some(end) = after.find(ch) {
                let num = &after[..end];
                if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                    return Some((&l[..idx], ch, num, &after[end + 1..]));
                }
            }
        }
    }
    None
}

fn try_rg_grep(
    pattern: &str,
    root: &Path,
    cwd: &Path,
    ext: Option<&str>,
    glob: Option<&str>,
    icase: bool,
    context: usize,
) -> Option<String> {
    let mut c = Command::new("rg");
    c.current_dir(cwd)
        .arg("--no-heading")
        .arg("--line-number")
        .arg("--color=never")
        .arg("--max-filesize=1500K");
    if icase {
        c.arg("-i");
    }
    if context > 0 {
        c.arg("-C").arg(context.to_string());
    }
    if let Some(e) = ext {
        c.arg("-g").arg(format!("*.{e}"));
    }
    if let Some(g) = glob {
        c.arg("--glob").arg(g);
    }
    for d in SKIP_DIRS {
        c.arg("-g").arg(format!("!{d}"));
    }
    c.arg("--").arg(pattern);
    let target = if root == cwd { ".".to_string() } else { rel(cwd, root) };
    c.arg(&target);
    if root.is_dir() {
        for d in [".damask", ".mk", ".github"] {
            let sub = root.join(d);
            if sub.is_dir() {
                c.arg(rel(cwd, &sub));
            }
        }
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let out = c.output().ok()?;
    match out.status.code() {
        Some(0) => {
            let raw = String::from_utf8_lossy(&out.stdout);
            let mut lines = Vec::new();
            let mut hit_count = 0usize;
            for l in raw.lines() {
                if let Some((p, sep, num, rest)) = split_rg_prefix(l) {
                    if sep == ':' {
                        hit_count += 1;
                        if hit_count > 100 {
                            lines.push("…[100 match limit; narrow the search]".into());
                            break;
                        }
                    }
                    let clean_p = p.replace('\\', "/");
                    let clean_p = clean_p.strip_prefix("./").unwrap_or(&clean_p);
                    let trimmed: String = rest.trim().chars().take(200).collect();
                    lines.push(format!("{clean_p}{sep}{num}{sep} {trimmed}"));
                } else {
                    lines.push(l.to_string());
                }
            }
            if lines.is_empty() {
                Some(format!("no matches for '{pattern}'"))
            } else {
                Some(cap_head(lines.join("\n"), ""))
            }
        }
        Some(1) => Some(format!("no matches for '{pattern}'")),
        _ => None,
    }
}

fn run_grep(args: &Value, ctx: &ToolCtx) -> String {
    let pattern = match str_arg(args, "pattern") {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => return "ERROR: empty pattern".into(),
        Err(e) => return e,
    };
    let icase = args.get("ignore_case").and_then(|v| v.as_bool()).unwrap_or(false);
    let ext = str_arg(args, "ext").ok().map(|e| e.trim_start_matches('.').to_lowercase());
    let glob = str_arg(args, "glob").ok().filter(|g| !g.trim().is_empty());
    let context = args.get("context").and_then(|v| v.as_u64()).unwrap_or(0).clamp(0, 5) as usize;
    let root = resolve(ctx.cwd, str_arg(args, "path").unwrap_or("."));

    if !ctx.cancel.load(Ordering::Relaxed) {
        if let Some(res) = try_rg_grep(pattern, &root, ctx.cwd, ext.as_deref(), glob, icase, context) {
            return res;
        }
    }

    let needle = if icase { pattern.to_lowercase() } else { pattern.to_string() };
    let mut hits = Vec::new();
    let mut match_count = 0usize;
    let mut files = 0usize;
    let mut stack = vec![root.clone()];
    if root.is_file() {
        stack.clear();
    }
    let check = |path: &Path, hits: &mut Vec<String>, match_count: &mut usize| {
        let Ok(meta) = fs::metadata(path) else { return };
        if meta.len() > 1_500_000 {
            return;
        }
        let Ok(bytes) = fs::read(path) else { return };
        if bytes.iter().take(2048).any(|&b| b == 0) {
            return;
        }
        let s = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = s.lines().collect();
        let match_indices: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| {
                let hay = if icase { line.to_lowercase() } else { (*line).to_string() };
                hay.contains(&needle).then_some(i)
            })
            .collect();
        if match_indices.is_empty() {
            return;
        }
        let rpath = rel(ctx.cwd, path);
        if context == 0 {
            for i in match_indices {
                let l: String = lines[i].trim().chars().take(200).collect();
                hits.push(format!("{rpath}:{}: {l}", i + 1));
                *match_count += 1;
                if *match_count >= 100 {
                    return;
                }
            }
            return;
        }
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &m in &match_indices {
            let lo = m.saturating_sub(context);
            let hi = (m + context).min(lines.len() - 1);
            if let Some(last) = ranges.last_mut() {
                if lo <= last.1 + 1 {
                    last.1 = last.1.max(hi);
                    continue;
                }
            }
            ranges.push((lo, hi));
        }
        for (ri, (lo, hi)) in ranges.into_iter().enumerate() {
            if ri > 0 {
                hits.push("--".into());
            }
            for idx in lo..=hi {
                let is_match = match_indices.binary_search(&idx).is_ok();
                let sep = if is_match { ':' } else { '-' };
                let l: String = lines[idx].trim().chars().take(200).collect();
                hits.push(format!("{rpath}{sep}{}{sep} {l}", idx + 1));
                if is_match {
                    *match_count += 1;
                }
            }
            if *match_count >= 100 {
                return;
            }
        }
    };
    if root.is_file() {
        check(&root, &mut hits, &mut match_count);
    }
    const MAX_FILES: usize = 20_000;
    let mut truncated = false;
    while let Some(dir) = stack.pop() {
        if match_count >= 100 || ctx.cancel.load(Ordering::Relaxed) {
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
                if should_visit_dir(&name) && !is_dir_link(&entry) {
                    stack.push(path);
                }
            } else {
                if let Some(ext) = &ext {
                    let e = path.extension().map(|e| e.to_string_lossy().to_lowercase());
                    if e.as_deref() != Some(ext.as_str()) {
                        continue;
                    }
                }
                if let Some(g) = glob {
                    let rpath = rel(ctx.cwd, &path);
                    let fname = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
                    if !glob_matches_file(g, &rpath, &fname) {
                        continue;
                    }
                }
                files += 1;
                check(&path, &mut hits, &mut match_count);
                if match_count >= 100 {
                    break;
                }
            }
        }
    }
    let cut = if truncated { format!("\n…[stopped after {MAX_FILES} files; narrow the path or glob]") } else { String::new() };
    if hits.is_empty() {
        format!("no matches for '{pattern}' ({files} files searched){cut}")
    } else {
        let more = if match_count >= 100 { "\n…[100 match limit; narrow the search]".to_string() } else { cut };
        cap_head(hits.join("\n") + &more, "")
    }
}

fn run_glob(args: &Value, ctx: &ToolCtx) -> String {
    let pattern = match str_arg(args, "pattern") {
        Ok(p) if !p.trim().is_empty() => p.trim(),
        Ok(_) => return "ERROR: empty pattern".into(),
        Err(e) => return e,
    };
    let path_str = str_arg(args, "path").unwrap_or(".");
    let root = resolve(ctx.cwd, path_str);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 500) as usize;

    const MAX_FILES: usize = 20_000;
    let mut matches = Vec::new();
    let mut scanned = 0usize;
    let mut dirs = 0usize;
    let mut stack = vec![root.clone()];
    let mut truncated = false;

    while let Some(dir) = stack.pop() {
        if ctx.cancel.load(Ordering::Relaxed) {
            break;
        }
        if scanned >= MAX_FILES || dirs >= MAX_FILES {
            truncated = true;
            break;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if dir == root => return format!("ERROR: {path_str}: {e}"),
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs += 1;
                let name = entry.file_name().to_string_lossy().to_string();
                if should_visit_dir(&name) && !is_dir_link(&entry) {
                    stack.push(path);
                }
            } else {
                scanned += 1;
                let rel_root = rel(&root, &path);
                let rel_cwd = rel(ctx.cwd, &path);
                if glob_match(pattern, &rel_root) || (root != ctx.cwd && glob_match(pattern, &rel_cwd)) {
                    matches.push(rel_cwd);
                }
            }
        }
    }

    matches.sort();
    matches.dedup();
    if matches.is_empty() {
        let cut = if truncated { format!(" (stopped after {MAX_FILES} files)") } else { String::new() };
        return format!("no files matched '{pattern}'{cut}");
    }
    let total = matches.len();
    let shown = total.min(limit);
    let mut out = matches[..shown].join("\n");
    if total > limit {
        out.push_str(&format!("\n…[showing {limit} of {total} matches; narrow the pattern or path]"));
    } else if truncated {
        out.push_str(&format!("\n…[stopped after {MAX_FILES} files; narrow the path]"));
    }
    cap_head(out, "")
}

// --- screenshot & show_image --------------------------------------------
fn clean_abs_path(path: &Path) -> PathBuf {
    let p = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    p
}

fn run_screenshot(args: &Value, ctx: &ToolCtx) -> String {
    let mode = str_arg(args, "mode").unwrap_or("screen").trim().to_ascii_lowercase();
    if mode != "screen" && mode != "window" {
        return format!("ERROR: unsupported screenshot mode '{mode}' (use \"screen\" or \"window\")");
    }
    let out_path = match str_arg(args, "path") {
        Ok(p) if !p.trim().is_empty() => {
            let path = resolve(ctx.cwd, p);
            // screenshot не має обходити підтвердження write: лише новий .png-файл
            let is_png = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
            if !is_png {
                return format!("ERROR: screenshot path must end with .png: {p}");
            }
            if path.exists() {
                return format!("ERROR: {p} already exists; choose a new file name");
            }
            path
        }
        _ => default_screenshot_path(),
    };
    if let Err(e) = media_path_ok(&out_path) {
        return e;
    }
    if let Some(dir) = out_path.parent() {
        if let Err(e) = fs::create_dir_all(dir) {
            return format!("ERROR: cannot create screenshot directory: {e}");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (mode, out_path);
        return "ERROR: screenshot is only supported on Windows".into();
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // шлях передаємо через змінну середовища: у PowerShell лапками є й ‘ ’ ‚ ‛, тож екранування `'` недостатньо
        let script = if mode == "window" {
            format!(
                "Add-Type -AssemblyName System.Windows.Forms,System.Drawing\n\
                 $code = @'\n\
                 [DllImport(\"user32.dll\")] public static extern IntPtr GetForegroundWindow();\n\
                 [DllImport(\"user32.dll\")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);\n\
                 [StructLayout(LayoutKind.Sequential)] public struct RECT {{ public int Left; public int Top; public int Right; public int Bottom; }}\n\
                 '@\n\
                 Add-Type -MemberDefinition $code -Name Win32Shot -Namespace Damask | Out-Null\n\
                 $hwnd = [Damask.Win32Shot]::GetForegroundWindow()\n\
                 $r = New-Object Damask.Win32Shot+RECT\n\
                 if ($hwnd -eq [IntPtr]::Zero -or -not [Damask.Win32Shot]::GetWindowRect($hwnd, [ref]$r) -or ($r.Right -le $r.Left) -or ($r.Bottom -le $r.Top)) {{\n\
                     $b = [System.Windows.Forms.SystemInformation]::VirtualScreen\n\
                     $x = $b.X; $y = $b.Y; $w = $b.Width; $h = $b.Height\n\
                 }} else {{\n\
                     $x = $r.Left; $y = $r.Top; $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top\n\
                 }}\n\
                 $bmp = New-Object System.Drawing.Bitmap($w, $h)\n\
                 $g = [System.Drawing.Graphics]::FromImage($bmp)\n\
                 $g.CopyFromScreen($x, $y, 0, 0, $bmp.Size)\n\
                 $bmp.Save($env:DAMASK_SHOT_PATH, [System.Drawing.Imaging.ImageFormat]::Png)\n\
                 $g.Dispose(); $bmp.Dispose()\n\
                 Write-Output \"$($w)x$($h)\""
            )
        } else {
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing\n\
             $b = [System.Windows.Forms.SystemInformation]::VirtualScreen\n\
             $w = $b.Width; $h = $b.Height\n\
             $bmp = New-Object System.Drawing.Bitmap($w, $h)\n\
             $g = [System.Drawing.Graphics]::FromImage($bmp)\n\
             $g.CopyFromScreen($b.X, $b.Y, 0, 0, $bmp.Size)\n\
             $bmp.Save($env:DAMASK_SHOT_PATH, [System.Drawing.Imaging.ImageFormat]::Png)\n\
             $g.Dispose(); $bmp.Dispose()\n\
             Write-Output \"$($w)x$($h)\""
                .to_string()
        };
        let mut c = Command::new("powershell.exe");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &ps_encoded_command(&script),
        ])
        .env("DAMASK_SHOT_PATH", &out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
        let output = match c.output() {
            Ok(o) => o,
            Err(e) => return format!("ERROR: failed to launch powershell for screenshot: {e}"),
        };
        if !output.status.success() || !out_path.is_file() {
            let err = decode_console(&output.stderr);
            return format!("ERROR: screenshot failed: {}", err.trim());
        }
        let stdout = decode_console(&output.stdout);
        let dims = stdout.lines().rev().find(|l| !l.trim().is_empty()).map(str::trim).unwrap_or("unknown");
        let full = clean_abs_path(&out_path);
        let full_str = full.display().to_string();
        format!("[MEDIA:{full_str}]\nScreenshot saved ({dims}): {full_str}")
    }
}

fn default_screenshot_path() -> PathBuf {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join("damask-screenshots").join(format!("shot_{ms}.png"))
}

/// Маркер `[MEDIA:шлях]` агент читає до першої `]` у рядку: такий шлях зламав би маркер.
fn media_path_ok(path: &Path) -> Result<(), String> {
    let s = path.to_string_lossy();
    if s.contains(']') || s.contains('\n') || s.contains('\r') {
        return Err(format!("ERROR: path {s} contains ']' or a line break; rename or copy the image first"));
    }
    Ok(())
}

/// Зображення цілком кодується в base64 у запит до моделі.
const MAX_IMAGE_BYTES: u64 = 10 << 20;

fn run_show_image(args: &Value, ctx: &ToolCtx) -> String {
    let p = match str_arg(args, "path") {
        Ok(p) if !p.trim().is_empty() => p,
        Ok(_) => return "ERROR: empty path".into(),
        Err(e) => return e,
    };
    let path = resolve(ctx.cwd, p);
    if !path.is_file() {
        return format!("ERROR: image file not found: {p}");
    }
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg")) {
        return format!("ERROR: unsupported image extension for {p} (expected .png, .jpg, or .jpeg)");
    }
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_IMAGE_BYTES {
        return format!("ERROR: {p} is too large to show ({}; limit {})", human(size), human(MAX_IMAGE_BYTES));
    }
    let abs = clean_abs_path(&path);
    if let Err(e) = media_path_ok(&abs) {
        return e;
    }
    let filename = abs.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string());
    format!("[MEDIA:{}]\nShowing image in chat: {filename}", abs.display())
}

// --- fetch & web_search (опційно) ---------------------------------------
fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn url_encode(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(hi), Some(lo)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
            out.push(b[i]);
            i += 1;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Loopback, приватні, link-local (169.254 — метадані хмар), CGNAT, ULA тощо.
fn is_private_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(v6) => {
            let s0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s0 & 0xfe00) == 0xfc00
                || (s0 & 0xffc0) == 0xfe80
                || v6.to_ipv4_mapped().is_some_and(|v4| is_private_ip(IpAddr::V4(v4)))
        }
    }
}

/// Хост не з публічного інтернету: IP-літерал приватної мережі, однослівне ім'я (intranet),
/// локальні суфікси або ім'я, що резолвиться в приватну адресу. Нерезолвний хост теж вважаємо локальним.
fn host_is_private(host: &str, port: u16) -> bool {
    use std::net::ToSocketAddrs;
    let h = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return is_private_ip(ip);
    }
    const LOCAL_SUFFIXES: [&str; 7] = [".localhost", ".local", ".internal", ".lan", ".home.arpa", ".intranet", ".corp"];
    if !h.contains('.') || LOCAL_SUFFIXES.iter().any(|s| h.ends_with(s)) {
        return true;
    }
    match (h.as_str(), port).to_socket_addrs() {
        Ok(addrs) => {
            let addrs: Vec<_> = addrs.collect();
            addrs.is_empty() || addrs.iter().any(|a| is_private_ip(a.ip()))
        }
        Err(_) => true,
    }
}

/// Розбір URL тим самим парсером, яким користується ureq: (хост, порт, чи є user:pass@).
fn url_parts(url: &str) -> Option<(String, u16, bool)> {
    let req = ureq::AgentBuilder::new().build().get(url);
    let ru = req.request_url().ok()?;
    let u = ru.as_url();
    let port = u.port_or_known_default()?;
    let creds = !u.username().is_empty() || u.password().is_some();
    Some((ru.host().to_string(), port, creds))
}

/// (чи хост публічний, чи можна віддати URL сторонньому сервісу r.jina.ai).
/// Jina — лише для публічного хоста без user:pass@ у URL.
fn fetch_policy(url: &str) -> (bool, bool) {
    match url_parts(url) {
        Some((host, port, creds)) => {
            let public = !host_is_private(&host, port);
            (public, public && !creds && !host.eq_ignore_ascii_case("r.jina.ai"))
        }
        None => (false, false),
    }
}

fn read_response_body(resp: ureq::Response, url: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    if let Err(e) = resp.into_reader().take(2_000_000).read_to_end(&mut bytes) {
        if bytes.is_empty() {
            return Err(format!("ERROR: fetch {url}: {e}"));
        }
    }
    Ok(bytes)
}

/// Резолвер для публічних URL: не дає редиректу чи DNS (rebinding) завести запит у локальну мережу.
fn public_only_resolver(netloc: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
    use std::net::ToSocketAddrs;
    let addrs: Vec<_> = netloc.to_socket_addrs()?.collect();
    if addrs.iter().any(|a| is_private_ip(a.ip())) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to follow a public URL into a local/private address",
        ));
    }
    Ok(addrs)
}

/// Прямий запит. Ok((текст, чи це HTML)). `public_only` — заборонити з'єднання з приватними адресами
/// (зокрема після редиректу).
fn fetch_direct(url: &str, public_only: bool) -> Result<(String, bool), (Option<u16>, String)> {
    let mut builder = ureq::AgentBuilder::new().timeout(Duration::from_secs(20));
    if public_only {
        builder = builder.resolver(public_only_resolver);
    }
    let resp = builder
        .build()
        .get(url)
        .set("Accept", "text/markdown, text/plain;q=0.8, text/html;q=0.7")
        .set("User-Agent", "damask-harness/1.1")
        .call();
    match resp {
        Err(ureq::Error::Status(code, r)) => Err((
            Some(code),
            format!("ERROR: fetch {url}: HTTP {code} {}", r.status_text()),
        )),
        Err(e) => Err((None, format!("ERROR: fetch {url}: {e}"))),
        Ok(r) => {
            let ct = r.content_type().to_ascii_lowercase();
            let is_raw = ct.contains("markdown") || ct.contains("plain") || ct.contains("json");
            let bytes = read_response_body(r, url).map_err(|e| (None, e))?;
            // не-UTF-8 сторінки й обрізання посеред символу не дають порожнього тексту
            let body = String::from_utf8_lossy(&bytes);
            if is_raw {
                Ok((body.into_owned(), false))
            } else {
                Ok((html_to_text(&body), true))
            }
        }
    }
}

/// Коли варто повторити через Jina: HTML-сторінка майже без тексту (JS-рендер) або 403/429.
/// Короткі JSON/plain-відповіді — нормальні, їх URL третій стороні не віддаємо.
fn wants_jina_fallback(direct: &Result<(String, bool), (Option<u16>, String)>) -> bool {
    match direct {
        Ok((text, is_html)) => *is_html && text.trim().chars().count() < 160,
        Err((code, _)) => matches!(code, Some(403 | 429)),
    }
}

fn fetch_via_jina(url: &str) -> Result<String, String> {
    let jina_url = format!("https://r.jina.ai/{url}");
    let resp = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .build()
        .get(&jina_url)
        .set("Accept", "text/markdown")
        .set("X-Retain-Images", "none")
        .set("User-Agent", "damask-harness/1.1")
        .call()
        .map_err(|e| format!("ERROR: jina fetch {url}: {e}"))?;
    let bytes = read_response_body(resp, &jina_url)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn run_fetch(args: &Value, cancel: &AtomicBool) -> String {
    let url = match str_arg(args, "url") {
        Ok(u) if u.starts_with("http://") || u.starts_with("https://") => u.trim(),
        Ok(_) => return "ERROR: url must start with http:// or https://".into(),
        Err(e) => return e,
    };
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let jina = args.get("jina").and_then(|v| v.as_bool()).unwrap_or(false);
    let default_max = if query.is_some() { 3600 } else { 8000 };
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .unwrap_or(default_max)
        .clamp(500, 16000) as usize;

    // публічний URL: jina дозволено, а прямий запит не пускаємо в локальну мережу (редиректи, DNS)
    let (public, can_jina) = fetch_policy(url);
    const VIA_JINA: &str = "[fetched via r.jina.ai]\n";
    let text = if jina && can_jina {
        match fetch_via_jina(url) {
            Ok(t) => format!("{VIA_JINA}{t}"),
            Err(jina_err) => match fetch_direct(url, true) {
                Ok((t, _)) => t,
                Err((_, direct_err)) => return format!("{jina_err}; direct fallback: {direct_err}"),
            },
        }
    } else {
        let direct = fetch_direct(url, public);
        if can_jina && !cancel.load(Ordering::Relaxed) && wants_jina_fallback(&direct) {
            match (direct, fetch_via_jina(url)) {
                (Ok((t, _)), Ok(jt)) if jt.trim().chars().count() > t.trim().chars().count() => format!("{VIA_JINA}{jt}"),
                (Ok((t, _)), _) => t,
                (Err(_), Ok(jt)) => format!("{VIA_JINA}{jt}"),
                (Err((_, direct_err)), Err(_)) => return direct_err,
            }
        } else {
            match direct {
                Ok((t, _)) => t,
                Err((_, direct_err)) => return direct_err,
            }
        }
    };

    if let Some(q) = query {
        filter_by_query(&text, q, max_chars)
    } else {
        let total = text.chars().count();
        if total <= max_chars {
            text
        } else {
            format!("{}\n…[truncated {} chars]", truncate_chars(&text, max_chars), total - max_chars)
        }
    }
}

fn is_tag_boundary(bytes: &[u8], pos: usize) -> bool {
    matches!(
        bytes.get(pos).copied(),
        Some(b' ' | b'>' | b'/' | b'\t' | b'\n' | b'\r')
    )
}

fn extract_main_region(html: &str) -> Option<&str> {
    let lower = html.to_ascii_lowercase();
    let lb = lower.as_bytes();
    for tag in ["main", "article"] {
        let open_pat = format!("<{tag}");
        let close_pat = format!("</{tag}>");
        let mut pos = 0;
        while let Some(rel) = lower[pos..].find(&open_pat) {
            let idx = pos + rel;
            let after_name = idx + open_pat.len();
            if matches!(
                lb.get(after_name).copied(),
                Some(b' ' | b'>' | b'\t' | b'\n' | b'\r')
            ) {
                if let Some(gt_rel) = lower[after_name..].find('>') {
                    let inner_start = after_name + gt_rel + 1;
                    if let Some(close_rel) = lower[inner_start..].find(&close_pat) {
                        return Some(&html[inner_start..inner_start + close_rel]);
                    }
                }
            }
            pos = after_name;
        }
    }
    None
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&#x27;", "'")
        .replace("&#X27;", "'")
        .replace("&ndash;", "-")
        .replace("&mdash;", "--")
        .replace("&hellip;", "...")
        .replace("&amp;", "&")
}

fn strip_html_raw(html: &str) -> String {
    const NOISE_TAGS: &[&str] = &[
        "script", "style", "noscript", "svg", "nav", "header", "footer", "aside", "form",
        "iframe", "template",
    ];
    const BLOCK_TAGS: &[&str] = &[
        "p", "/p", "div", "/div", "h1", "/h1", "h2", "/h2", "h3", "/h3", "h4", "/h4", "h5",
        "/h5", "h6", "/h6", "li", "/li", "tr", "/tr", "br", "section", "/section", "blockquote",
        "/blockquote", "pre", "/pre",
    ];

    // ASCII-нижній регістр зберігає байтові зсуви (to_lowercase — ні)
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 3);
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            let rest = &lower[i + 1..];
            let rest_b = rest.as_bytes();
            let mut matched_noise = false;
            for &tag in NOISE_TAGS {
                if rest.starts_with(tag) && is_tag_boundary(rest_b, tag.len()) {
                    let close = format!("</{tag}");
                    if tag != "script" && tag != "style" {
                        if let Some(gt) = html[i..].find('>') {
                            if gt > 0 && b[i + gt - 1] == b'/' {
                                i += gt + 1;
                                matched_noise = true;
                                break;
                            }
                        }
                    }
                    i = lower[i..].find(&close).map(|j| i + j).unwrap_or(b.len());
                    if i < b.len() {
                        i = html[i..].find('>').map(|j| i + j + 1).unwrap_or(b.len());
                    }
                    matched_noise = true;
                    break;
                }
            }
            if matched_noise {
                out.push('\n');
                continue;
            }
            let is_block = BLOCK_TAGS
                .iter()
                .any(|&tag| rest.starts_with(tag) && is_tag_boundary(rest_b, tag.len()));
            // Перевіряємо HTML-коментарі <!-- ... -->
            if rest.starts_with("!--") {
                i = html[i..].find("-->").map(|j| i + j + 3).unwrap_or(b.len());
                continue;
            }
            match html[i..].find('>') {
                Some(j) => i += j + 1,
                None => break,
            }
            out.push(if is_block { '\n' } else { ' ' });
        } else {
            let next = html[i..].find('<').map(|j| i + j).unwrap_or(b.len());
            out.push_str(&html[i..next]);
            i = next;
        }
    }

    let decoded = decode_html_entities(&out);
    let mut res = String::new();
    let mut prev_blank = true;
    let mut prev_line = String::new();
    for raw_line in decoded.lines() {
        let line = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            if !prev_blank && !res.is_empty() {
                res.push('\n');
                prev_blank = true;
            }
        } else {
            if line == prev_line {
                continue;
            }
            res.push_str(&line);
            res.push('\n');
            prev_line = line;
            prev_blank = false;
        }
    }
    res.trim_end_matches('\n').to_string()
}

/// Розумне HTML → чистий текст (видаляє nav/footer/script, віддає перевагу <main>/<article>).
pub fn html_to_text(html: &str) -> String {
    if !html.contains('<') {
        return html.to_string();
    }
    if let Some(region) = extract_main_region(html) {
        let cleaned = strip_html_raw(region);
        if cleaned.chars().count() >= 200 {
            return cleaned;
        }
    }
    strip_html_raw(html)
}

/// Відібрати найрелевантніші блоки тексту за запитом у межах `max_chars`.
pub fn filter_by_query(text: &str, query: &str, max_chars: usize) -> String {
    let mut terms: Vec<String> = Vec::new();
    for raw in query.split_whitespace() {
        let t = raw
            .trim_matches(|c: char| {
                matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | '"' | '\'' | '(' | ')' | '[' | ']')
            })
            .to_lowercase();
        if t.chars().count() >= 2 && !terms.contains(&t) {
            terms.push(t);
        }
    }
    if terms.is_empty() {
        return truncate_chars(text, max_chars).to_string();
    }

    let mut blocks: Vec<&str> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .collect();
    if blocks.len() < 3 {
        blocks = text.lines().map(str::trim).filter(|b| !b.is_empty()).collect();
    }

    let mut scored: Vec<(usize, usize)> = blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, b)| {
            let lower = b.to_lowercase();
            let mut distinct = 0usize;
            let mut total = 0usize;
            for t in &terms {
                let hits = lower.matches(t.as_str()).count();
                if hits > 0 {
                    distinct += 1;
                    total += hits;
                }
            }
            let score = distinct * 3 + total;
            (score > 0).then_some((idx, score))
        })
        .collect();

    if scored.is_empty() {
        return format!(
            "[no exact matches for query; showing page start]\n{}",
            truncate_chars(text, max_chars)
        );
    }

    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut selected = vec![false; blocks.len()];
    let mut used = 0usize;
    let mut picked_order = Vec::new();
    for &(idx, _) in &scored {
        let blen = blocks[idx].chars().count();
        let sep = if used == 0 { 0 } else { 2 };
        if used == 0 || used + sep + blen <= max_chars {
            selected[idx] = true;
            used += sep + blen;
            picked_order.push(idx);
        }
    }
    for idx in picked_order {
        if idx + 1 < blocks.len() && !selected[idx + 1] {
            let next_len = blocks[idx + 1].chars().count();
            if used + 2 + next_len <= max_chars {
                selected[idx + 1] = true;
                used += 2 + next_len;
            }
        }
    }

    let joined: String = blocks
        .iter()
        .enumerate()
        .filter(|(i, _)| selected[*i])
        .map(|(_, b)| *b)
        .collect::<Vec<_>>()
        .join("\n\n");
    truncate_chars(&joined, max_chars).to_string()
}

fn unwrap_ddg_url(href: &str) -> String {
    let trimmed = href.trim();
    if let Some(pos) = trimmed.find("uddg=") {
        let rest = &trimmed[pos + 5..];
        let raw = rest.split('&').next().unwrap_or(rest);
        let decoded = url_decode(raw);
        if decoded.starts_with("//") {
            return format!("https:{decoded}");
        }
        return decoded;
    }
    if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let pat_eq = format!("{attr}=");
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&pat_eq) {
        let idx = pos + rel;
        let boundary_ok = idx == 0
            || matches!(
                lower.as_bytes()[idx - 1],
                b' ' | b'\t' | b'\n' | b'\r' | b'<'
            );
        if boundary_ok {
            let after = tag[idx + pat_eq.len()..].trim_start();
            if let Some(q) = after.bytes().next().filter(|&c| c == b'"' || c == b'\'') {
                let inner = &after[1..];
                if let Some(end) = inner.find(q as char) {
                    return Some(decode_html_entities(&inner[..end]));
                }
            }
        }
        pos = idx + pat_eq.len();
    }
    None
}

fn strip_inline_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let b = s.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            match s[i..].find('>') {
                Some(j) => i += j + 1,
                None => break,
            }
        } else {
            let next = s[i..].find('<').map(|j| i + j).unwrap_or(b.len());
            out.push_str(&s[i..next]);
            i = next;
        }
    }
    decode_html_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_snippet_near(window: &str, marker: &str) -> String {
    let lower = window.to_ascii_lowercase();
    let Some(m_pos) = lower.find(marker) else {
        return String::new();
    };
    let Some(tag_start) = lower[..m_pos].rfind('<') else {
        return String::new();
    };
    let tag_name = lower[tag_start + 1..]
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or("");
    if tag_name.is_empty() {
        return String::new();
    }
    let Some(gt_rel) = window[m_pos..].find('>') else {
        return String::new();
    };
    let content_start = m_pos + gt_rel + 1;
    let close_pat = format!("</{tag_name}");
    let content_end = lower[content_start..]
        .find(&close_pat)
        .map(|j| content_start + j)
        .unwrap_or(window.len());
    strip_inline_html(&window[content_start..content_end])
}

fn parse_ddg_with_markers(
    html: &str,
    limit: usize,
    link_marker: &str,
    snippet_marker: &str,
) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while out.len() < limit {
        let Some(rel) = lower[pos..].find("<a") else {
            break;
        };
        let a_start = pos + rel;
        let after_a = a_start + 2;
        if !matches!(
            lower.as_bytes().get(after_a).copied(),
            Some(b' ' | b'\t' | b'\n' | b'\r')
        ) {
            pos = after_a;
            continue;
        }
        let Some(gt_rel) = html[a_start..].find('>') else {
            break;
        };
        let open_end = a_start + gt_rel;
        let open_tag = &html[a_start..=open_end];
        if !open_tag.to_ascii_lowercase().contains(link_marker) {
            pos = open_end + 1;
            continue;
        }
        let Some(close_rel) = lower[open_end + 1..].find("</a>") else {
            pos = open_end + 1;
            continue;
        };
        let title_end = open_end + 1 + close_rel;
        let title = strip_inline_html(&html[open_end + 1..title_end]);
        let url = extract_attr(open_tag, "href")
            .map(|h| unwrap_ddg_url(&h))
            .unwrap_or_default();

        let next_pos = title_end + 4;
        if !title.is_empty()
            && !url.is_empty()
            && (url.starts_with("http://") || url.starts_with("https://"))
            && !url.contains("duckduckgo.com/y.js")
            && !out.iter().any(|(_, u, _)| u == &url)
        {
            let window_end = lower[next_pos..]
                .find(link_marker)
                .map(|j| next_pos + j)
                .unwrap_or_else(|| floor_boundary(html, html.len().min(next_pos + 2500)));
            let snippet = extract_snippet_near(&html[next_pos..window_end], snippet_marker);
            out.push((title, url, snippet));
        }
        pos = next_pos;
    }
    out
}

pub fn parse_ddg_html(html: &str, limit: usize) -> Vec<(String, String, String)> {
    parse_ddg_with_markers(html, limit, "result__a", "result__snippet")
}

fn parse_ddg_lite(html: &str, limit: usize) -> Vec<(String, String, String)> {
    parse_ddg_with_markers(html, limit, "result-link", "result-snippet")
}

fn ddg_get(url: &str) -> Result<String, String> {
    let resp = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .build()
        .get(url)
        .set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
        .set("Accept", "text/html")
        .call()
        .map_err(|e| format!("ERROR: web_search: {e}"))?;
    let bytes = read_response_body(resp, url)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn run_web_search(args: &Value) -> String {
    let query = match str_arg(args, "query") {
        Ok(q) if !q.trim().is_empty() => q.trim(),
        Ok(_) => return "ERROR: argument 'query' cannot be empty".into(),
        Err(e) => return e,
    };
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(6)
        .clamp(1, 10) as usize;
    let encoded = url_encode(query);

    let html_url = format!("https://html.duckduckgo.com/html/?q={encoded}");
    let mut last_err = None;
    let mut results = match ddg_get(&html_url) {
        Ok(body) => parse_ddg_html(&body, limit),
        Err(e) => {
            last_err = Some(e);
            Vec::new()
        }
    };

    if results.is_empty() {
        let lite_url = format!("https://lite.duckduckgo.com/lite/?q={encoded}");
        match ddg_get(&lite_url) {
            Ok(body) => results = parse_ddg_lite(&body, limit),
            Err(e) => {
                if let Some(prev) = last_err {
                    return format!("{prev}; {e}");
                }
                last_err = Some(e);
            }
        }
    }

    if results.is_empty() {
        return last_err.unwrap_or_else(|| "No search results found.".into());
    }

    let mut out = String::new();
    for (idx, (title, url, snippet)) in results.into_iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{}. {title}\n   {url}\n", idx + 1));
        if !snippet.is_empty() {
            let snip = if snippet.chars().count() > 180 {
                format!("{}...", truncate_chars(&snippet, 177))
            } else {
                snippet
            };
            out.push_str(&format!("   {snip}\n"));
        }
    }
    out.trim_end().to_string()
}

/// Тули, яким у режимі Ask потрібне підтвердження.
pub fn needs_approval(name: &str) -> bool {
    matches!(name, "bash" | "write" | "edit" | "multi_edit" | "fetch")
}

pub fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "bash" | "read" | "write" | "edit" | "multi_edit" | "ls" | "grep" | "glob" | "screenshot" | "show_image" | "fetch" | "web_search"
    )
}

/// Виконати вбудований тул. Повертає текст для message role=tool.
pub fn run(name: &str, args: &Value, ctx: &ToolCtx) -> String {
    match name {
        "bash" => run_bash(args, ctx),
        "read" => run_read(args, ctx),
        "write" => run_write(args, ctx),
        "edit" => run_edit(args, ctx),
        "multi_edit" => run_multi_edit(args, ctx),
        "ls" => run_ls(args, ctx),
        "grep" => run_grep(args, ctx),
        "glob" => run_glob(args, ctx),
        "screenshot" => run_screenshot(args, ctx),
        "show_image" => run_show_image(args, ctx),
        "fetch" => run_fetch(args, ctx.cancel),
        "web_search" => run_web_search(args),
        other => format!("ERROR: unknown tool '{other}'"),
    }
}

/// Короткий опис виклику для GUI (команда/шлях/патерн).
pub fn summarize_args(name: &str, args: &str) -> String {
    let v: Value = parse_args(args).unwrap_or(Value::Null);
    let pick = |k: &str| str_arg(&v, k).ok().map(String::from);
    let s = match canonical_name(name) {
        "bash" => pick("cmd").or_else(|| pick("command")),
        "read" | "write" | "edit" | "ls" | "show_image" => pick("path"),
        "multi_edit" => {
            let n = v.get("edits").and_then(|e| e.as_array()).map(|a| a.len()).unwrap_or(0);
            pick("path").map(|p| format!("{p} ({n} edits)"))
        }
        "screenshot" => pick("mode").or_else(|| pick("path")),
        "grep" | "glob" => pick("pattern").map(|p| format!("«{p}»{}", pick("path").map(|x| lf!(" in {x}", " у {x}")).unwrap_or_default())),
        "fetch" => pick("url").map(|u| match pick("query") {
            Some(q) => format!("{u} · {q}"),
            None => u,
        }),
        "web_search" => pick("query"),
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
            "Run a command in project dir (cmd default, or shell=\"powershell\").",
            json!({"type":"object","properties":{"cmd":{"type":"string"},"shell":{"type":"string","enum":["cmd","powershell"]},"timeout":{"type":"integer"}},"required":["cmd"]}),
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
            "Replace old_text with new_text in a file (unique unless replace_all).",
            json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_text","new_text"]}),
        ),
        ToolDef::new(
            "multi_edit",
            "Apply multiple exact search-and-replace edits to one file atomically (all succeed or none written).",
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "edits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_text": {"type": "string"},
                                "new_text": {"type": "string"}
                            },
                            "required": ["old_text", "new_text"]
                        }
                    }
                },
                "required": ["path", "edits"]
            }),
        ),
        ToolDef::new(
            "ls",
            "List a directory (recursive=true for a tree, skips build dirs).",
            json!({"type":"object","properties":{"path":{"type":"string"},"recursive":{"type":"boolean"}}}),
        ),
        ToolDef::new(
            "grep",
            "Search text in files recursively (ext/glob/context/ignore_case).",
            json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"ext":{"type":"string"},"glob":{"type":"string"},"context":{"type":"integer"},"ignore_case":{"type":"boolean"}},"required":["pattern"]}),
        ),
        ToolDef::new(
            "glob",
            "Find files by glob pattern (*, ?, **), skipping build dirs.",
            json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"limit":{"type":"integer"}},"required":["pattern"]}),
        ),
        ToolDef::new(
            "screenshot",
            "Capture a Windows screenshot (mode: screen|window) and show it in chat.",
            json!({"type":"object","properties":{"mode":{"type":"string","enum":["screen","window"]},"path":{"type":"string"}}}),
        ),
        ToolDef::new(
            "show_image",
            "Display a local PNG/JPG image inline in chat.",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        ),
    ];
    if web {
        v.push(ToolDef::new(
            "web_search",
            "Search the web cleanly (returns ~6 compact title/URL/snippet results).",
            json!({"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}),
        ));
        v.push(ToolDef::new(
            "fetch",
            "Fetch a URL as clean Markdown/text (auto query-filter & Jina fallback).",
            json!({"type":"object","properties":{"url":{"type":"string"},"query":{"type":"string"},"jina":{"type":"boolean"},"max_chars":{"type":"integer"}},"required":["url"]}),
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
        assert_eq!(all.len(), 12);
        let total: usize = all.iter().map(|d| serde_json::to_string(d).unwrap().len()).sum();
        assert!(total < 3600, "схеми тулів мають бути стислими: {total}");
        assert_eq!(defs(false).len(), 10);
    }

    #[test]
    fn html_to_text_strips_nav_footer_and_prefers_main() {
        let padding = "Rust async runtime documentation covers spawning tasks, timers, channels, and structured concurrency across multi-threaded executors in production services. ".repeat(2);
        let html = format!(
            "<html><head><title>Docs</title><style>.a{{color:red}}</style></head>\
             <body><header><nav>Menu Home Docs Blog</nav></header>\
             <aside>Sidebar ads</aside>\
             <main><h1>Async Guide</h1><p>{padding}</p><p>Key &mdash; details &amp; &#39;tips&#39;&hellip;</p></main>\
             <footer>Copyright 2026</footer></body></html>"
        );
        let text = html_to_text(&html);
        assert!(text.contains("Async Guide"), "{text}");
        assert!(text.contains("Key -- details & 'tips'..."), "{text}");
        assert!(!text.contains("Menu Home Docs Blog"), "{text}");
        assert!(!text.contains("Sidebar ads"), "{text}");
        assert!(!text.contains("Copyright 2026"), "{text}");
        assert!(!text.contains("color:red"), "{text}");

        // Перевірка межі тегу: <navigation> не має вирізатись як <nav>
        let edge = "<html><body><navigation><p>Keep navigation tag</p></navigation><nav><p>Drop nav</p></nav></body></html>";
        let edge_text = html_to_text(edge);
        assert!(edge_text.contains("Keep navigation tag"), "{edge_text}");
        assert!(!edge_text.contains("Drop nav"), "{edge_text}");
    }

    #[test]
    fn filter_by_query_returns_relevant_sections_only() {
        let doc = [
            "Introduction to general project layout and license terms.",
            "Database migrations run automatically on startup when enabled.",
            "Configuring TLS certificates and mutual authentication for gRPC endpoints.",
            "Subsequent paragraph explaining certificate rotation intervals.",
            "Unrelated appendix about logging formats and metrics.",
        ]
        .join("\n\n");

        let filtered = filter_by_query(&doc, "TLS certificates", 220);
        assert!(filtered.contains("Configuring TLS certificates"), "{filtered}");
        assert!(filtered.contains("certificate rotation"), "{filtered}");
        assert!(!filtered.contains("license terms"), "{filtered}");

        let miss = filter_by_query(&doc, "quantum flux", 40);
        assert!(miss.starts_with("[no exact matches for query; showing page start]\n"), "{miss}");
        assert!(miss.contains("Introduction to general"), "{miss}");
    }

    #[test]
    fn parse_ddg_html_extracts_titles_unwrapped_urls_and_snippets() {
        let html = r##"
        <div class="result">
          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust-lang.org%2Fbook%2F&amp;rut=abc">The <b>Rust</b> Book</a>
          <a class="result__snippet" href="#">Learn <b>Rust</b> programming &amp; ownership.</a>
        </div>
        <div class="result">
          <a class="result__a" href="https://duckduckgo.com/y.js?ad_provider=foo">Sponsored Ad</a>
          <a class="result__snippet" href="#">Buy stuff</a>
        </div>
        <div class="result">
          <a class="result__a" href="//example.com/guide">Example &ndash; Guide</a>
          <div class="result__snippet">Step-by-step &hellip; guide</div>
        </div>
        "##;
        let res = parse_ddg_html(html, 6);
        assert_eq!(res.len(), 2, "{res:?}");
        assert_eq!(res[0].0, "The Rust Book");
        assert_eq!(res[0].1, "https://doc.rust-lang.org/book/");
        assert_eq!(res[0].2, "Learn Rust programming & ownership.");
        assert_eq!(res[1].0, "Example - Guide");
        assert_eq!(res[1].1, "https://example.com/guide");
        assert_eq!(res[1].2, "Step-by-step ... guide");
    }

    #[test]
    fn url_encode_and_decode_roundtrip() {
        let orig = "rust async/await & tokio: v1.0 (привіт)!";
        let enc = url_encode(orig);
        assert!(!enc.contains(' '));
        assert!(enc.contains('+'));
        assert_eq!(url_decode(&enc), orig);
        assert_eq!(url_decode("a+b%20c%2F1"), "a b c/1");
    }

    #[test]
    fn strip_ansi_and_progress_bars() {
        assert_eq!(strip_ansi("\x1b[31;1merror\x1b[0m: bad"), "error: bad");
        assert_eq!(strip_ansi("\x1b]0;Window Title\x07ok"), "ok");
        assert_eq!(strip_ansi("\x1b]8;;https://x\x1b\\link\x1b]8;;\x1b\\"), "link");
        assert_eq!(strip_ansi("\x1bMпривіт\x1b[2K!"), "привіт!");
        assert_eq!(strip_ansi("10%\r50%\r100%\r\nnext\r\n"), "100%\nnext\n");
        assert_eq!(strip_ansi("a\rb"), "b");
        assert_eq!(strip_ansi("unterminated\x1b[12"), "unterminated");
    }

    #[test]
    fn base64_utf16le_and_powershell_command() {
        assert_eq!(base64_utf16le("hi"), "aABpAA==");
        assert_eq!(base64_utf16le(""), "");
        let enc = ps_encoded_command("Get-Location");
        assert!(!enc.is_empty());
        assert_eq!(enc.len() % 4, 0);
        #[cfg(windows)]
        {
            let c = shell_command("Get-Location", "powershell").unwrap();
            assert_eq!(c.get_program(), "powershell.exe");
            let args: Vec<_> = c.get_args().collect();
            assert_eq!(args[0], "-NoProfile");
            assert_eq!(args[1], "-NonInteractive");
            assert_eq!(args[2], "-ExecutionPolicy");
            assert_eq!(args[3], "Bypass");
            assert_eq!(args[4], "-EncodedCommand");
            assert_eq!(args[5], enc.as_str());
        }
        let mut msg = "'ls' is not recognized as an internal or external command".to_string();
        append_posix_hint_if_needed("ls -la", "cmd", true, &mut msg);
        assert!(msg.contains("[hint: use built-in read/grep/ls/glob tools or pass shell=\"powershell\"]"), "{msg}");
    }

    #[test]
    fn glob_match_and_run_glob() {
        assert!(glob_match("*.rs", "main.rs"));
        assert!(!glob_match("*.rs", "src/main.rs"));
        assert!(glob_match("**/*.rs", "main.rs"));
        assert!(glob_match("**/*.rs", "src/main.rs"));
        assert!(glob_match("**/*.rs", "src/sub/main.rs"));
        assert!(glob_match("src/**/mod.rs", "src/mod.rs"));
        assert!(glob_match("src/**/mod.rs", "src/a/b/mod.rs"));
        assert!(glob_match("a?c.txt", "abc.txt"));
        assert!(!glob_match("a?c.txt", "a/c.txt"));

        assert_eq!(canonical_name("glob"), "glob");
        assert_eq!(canonical_name("find_files"), "glob");
        assert_eq!(canonical_name("search_files_glob"), "glob");
        assert!(is_builtin("glob"));

        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_glob"));
        fs::create_dir_all(dir.join("src/sub")).unwrap();
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::create_dir_all(dir.join(".damask")).unwrap();
        fs::create_dir_all(dir.join(".hidden")).unwrap();
        fs::write(dir.join("src/a.rs"), "").unwrap();
        fs::write(dir.join("src/sub/b.rs"), "").unwrap();
        fs::write(dir.join("src/c.txt"), "").unwrap();
        fs::write(dir.join("target/debug/d.rs"), "").unwrap();
        fs::write(dir.join(".damask/cmd.md"), "").unwrap();
        fs::write(dir.join(".hidden/e.rs"), "").unwrap();

        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("glob", &json!({"pattern": "**/*.rs"}), &ctx);
        assert!(r.contains("src/a.rs") && r.contains("src/sub/b.rs"), "{r}");
        assert!(!r.contains("target") && !r.contains(".hidden") && !r.contains("c.txt"), "{r}");

        let r = run("glob", &json!({"pattern": ".damask/*"}), &ctx);
        assert!(r.contains(".damask/cmd.md"), "{r}");

        let r = run("glob", &json!({"pattern": "*.rs", "path": "src"}), &ctx);
        assert!(r.contains("src/a.rs") && !r.contains("src/sub/b.rs"), "{r}");

        let r = run("glob", &json!({"pattern": "**/*.rs", "limit": 1}), &ctx);
        assert!(r.contains("src/a.rs") && r.contains("showing 1 of 2"), "{r}");

        let r = run("glob", &json!({"pattern": "*.nope"}), &ctx);
        assert!(r.contains("no files matched"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn grep_context_and_glob_filter() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_grep_ctx"));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.rs"), "line1\nneedle\nline3\n").unwrap();
        fs::write(dir.join("src/b.txt"), "line1\nneedle\nline3\n").unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("grep", &json!({"pattern": "needle", "context": 1, "glob": "*.rs"}), &ctx);
        assert!(r.contains("src/a.rs:2") && r.contains("line1") && r.contains("line3"), "{r}");
        assert!(!r.contains("b.txt"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn run_edit_returns_context_snippet() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_edit_ctx"));
        fs::write(dir.join("f.txt"), "l1\nl2\nl3\nl4\nl5\nl6\n").unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("edit", &json!({"path": "f.txt", "old_text": "l3", "new_text": "L3"}), &ctx);
        assert!(r.starts_with("edited f.txt:"), "{r}");
        assert!(r.contains("2| l2") && r.contains("3| L3") && r.contains("4| l4"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn show_image_validates_file_and_extension() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_show_img"));
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let png = dir.join("demo.png");
        fs::write(&png, [0x89u8, b'P', b'N', b'G']).unwrap();
        let txt = dir.join("note.txt");
        fs::write(&txt, "hi").unwrap();

        let ok = run("show_image", &json!({"path": "demo.png"}), &ctx);
        assert!(ok.starts_with("[MEDIA:"), "{ok}");
        assert!(ok.contains("Showing image in chat: demo.png"), "{ok}");

        let bad_ext = run("show_image", &json!({"path": "note.txt"}), &ctx);
        assert!(bad_ext.starts_with("ERROR:"), "{bad_ext}");

        let missing = run("show_image", &json!({"path": "missing.jpg"}), &ctx);
        assert!(missing.starts_with("ERROR:"), "{missing}");

        for t in ["glob", "screenshot", "show_image", "read", "ls", "grep"] {
            assert!(!needs_approval(t), "{t} should not need approval");
            assert!(is_builtin(t), "{t} should be builtin");
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn multi_edit_applies_multiple_hunks_atomically() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_multi_edit_ok"));
        let snap_dir = dir.join("snap");
        fs::write(dir.join("code.rs"), "fn alpha() {\r\n    let a = 1;\r\n    let b = 2;\r\n}\r\n").unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: Some(&snap_dir) };

        assert_eq!(canonical_name("multi_edit"), "multi_edit");
        assert_eq!(canonical_name("multiedit"), "multi_edit");
        assert!(is_builtin("multi_edit"));
        assert!(needs_approval("multi_edit"));
        assert_eq!(
            summarize_args("multi_edit", r#"{"path":"code.rs","edits":[{"old_text":"a","new_text":"b"},{"old_text":"c","new_text":"d"}]}"#),
            "code.rs (2 edits)"
        );

        let out = run(
            "multi_edit",
            &json!({
                "path": "code.rs",
                "edits": [
                    {"old_text": "let a = 1;\n    let b = 2;", "new_text": "let a = 10;\n    let b = 20;"},
                    {"old_text": "fn alpha() {\n    let a = 10;", "new_text": "fn beta() {\n    let a = 10;"}
                ]
            }),
            &ctx,
        );
        assert!(out.starts_with("OK: applied 2 edit(s) to code.rs"), "{out}");
        assert_eq!(
            fs::read_to_string(dir.join("code.rs")).unwrap(),
            "fn beta() {\r\n    let a = 10;\r\n    let b = 20;\r\n}\r\n"
        );
        assert!(snap_dir.join("manifest.json").exists(), "snapshot should be taken before writing");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn multi_edit_leaves_file_untouched_when_any_hunk_fails() {
        let (dir, cancel) = ctx_in(&std::env::temp_dir().join("mk_tools_multi_edit_fail"));
        let snap_dir = dir.join("snap");
        let original = "dup\none\ndup\n";
        fs::write(dir.join("f.txt"), original).unwrap();
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: Some(&snap_dir) };

        // edit #1 succeeds in memory, edit #2 is not found -> nothing written, no snapshot
        let r1 = run(
            "multi_edit",
            &json!({
                "path": "f.txt",
                "edits": [
                    {"old_text": "one", "new_text": "ONE"},
                    {"old_text": "missing", "new_text": "X"}
                ]
            }),
            &ctx,
        );
        assert!(r1.starts_with("ERROR: edit #2 old_text not found"), "{r1}");
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), original);
        assert!(!snap_dir.join("manifest.json").exists(), "snapshot must not be taken on failure");

        // non-unique match fails cleanly
        let r2 = run(
            "multi_edit",
            &json!({
                "path": "f.txt",
                "edits": [
                    {"old_text": "one", "new_text": "ONE"},
                    {"old_text": "dup", "new_text": "DUP"}
                ]
            }),
            &ctx,
        );
        assert!(r2.starts_with("ERROR: edit #2 old_text matched 2 times"), "{r2}");
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), original);
        assert!(!snap_dir.join("manifest.json").exists(), "snapshot must not be taken on failure");

        // empty old_text fails cleanly
        let r3 = run(
            "multi_edit",
            &json!({
                "path": "f.txt",
                "edits": [{"old_text": "", "new_text": "x"}]
            }),
            &ctx,
        );
        assert!(r3.starts_with("ERROR: edit #1"), "{r3}");
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), original);
        fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mk_tools_rv_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Одноразовий HTTP-сервер на loopback.
    fn serve_once(body: &'static str, ctype: &'static str) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}/page")
    }

    #[test]
    fn private_ips_are_detected() {
        for ip in ["127.0.0.2", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:192.168.1.1"] {
            assert!(is_private_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.215.14", "8.8.8.8", "172.32.0.1", "2606:4700::1111"] {
            assert!(!is_private_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn fetch_policy_keeps_private_urls_and_credentials_away_from_jina() {
        for url in [
            "http://localhost:3000/",
            "http://LOCALHOST./x",
            "http://127.0.0.2:8080/",
            "http://172.20.0.5/api",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]:8000/",
            "http://[fd12::1]/",
            "http://intranet/wiki",
            "http://printer.local/",
            "http://app.localhost/",
            "http://2130706433/",
            "http://0.0.0.0:5000/",
        ] {
            assert_eq!(fetch_policy(url), (false, false), "{url}");
        }
        // публічний IP-літерал: DNS не потрібен
        assert_eq!(fetch_policy("https://93.184.215.14/docs?q=1"), (true, true));
        // облікові дані в URL не віддаємо третій стороні
        assert_eq!(fetch_policy("https://user:secret@93.184.215.14/"), (true, false));
    }

    #[test]
    fn jina_fallback_only_for_thin_html_or_blocked() {
        assert!(wants_jina_fallback(&Ok(("".into(), true))));
        assert!(!wants_jina_fallback(&Ok(("{\"ok\":true}".into(), false))), "short JSON is a real answer");
        assert!(!wants_jina_fallback(&Ok(("x".repeat(400), true))));
        assert!(wants_jina_fallback(&Err((Some(403), String::new()))));
        assert!(wants_jina_fallback(&Err((Some(429), String::new()))));
        assert!(!wants_jina_fallback(&Err((Some(404), String::new()))));
        assert!(!wants_jina_fallback(&Err((None, String::new()))));
    }

    #[test]
    fn public_only_fetch_refuses_private_addresses() {
        // так само спрацює після редиректу з публічного сайту: резолвер спільний для всіх переходів
        let err = fetch_direct("http://127.0.0.1:9/", true).unwrap_err();
        assert!(err.1.contains("private"), "{}", err.1);
    }

    #[test]
    fn local_fetch_works_without_jina() {
        let cancel = AtomicBool::new(false);
        let url = serve_once("<html><body><p>tiny local page</p></body></html>", "text/html");
        let out = run_fetch(&json!({ "url": url }), &cancel);
        assert!(out.contains("tiny local page"), "{out}");
        assert!(!out.contains("jina"), "{out}");
        let url = serve_once("{\"ok\":true}", "application/json");
        let out = run_fetch(&json!({ "url": url }), &cancel);
        assert_eq!(out, "{\"ok\":true}");
    }

    #[test]
    fn ddg_parser_survives_multibyte_text_at_window_edge() {
        // без наступного посилання вікно сніпета = +2500 байт; «я» — 2 байти, а префікс у 29 ASCII-байтів
        // робить межу непарною, тобто посеред символу
        for prefix in ["", "x"] {
            let html = format!(
                "<a class=\"result__a\" href=\"https://example.com/\">Title</a>{prefix}<div class=\"result__snippet\">{}</div>",
                "я".repeat(2000)
            );
            let res = parse_ddg_html(&html, 5);
            assert_eq!(res.len(), 1);
            assert_eq!(res[0].1, "https://example.com/");
            assert!(res[0].2.starts_with("яяя"), "{:?}", res[0].2.chars().take(5).collect::<String>());
        }
    }

    #[test]
    fn screenshot_refuses_overwrite_and_bad_paths() {
        let dir = tmp("shot");
        let cancel = AtomicBool::new(false);
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        fs::write(dir.join("main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("old.png"), "png").unwrap();
        let r = run("screenshot", &json!({"path": "main.rs"}), &ctx);
        assert!(r.contains("must end with .png"), "{r}");
        let r = run("screenshot", &json!({"path": "old.png"}), &ctx);
        assert!(r.contains("already exists"), "{r}");
        let r = run("screenshot", &json!({"path": "shot[1].png"}), &ctx);
        assert!(r.contains("contains ']'"), "{r}");
        assert_eq!(fs::read_to_string(dir.join("main.rs")).unwrap(), "fn main() {}");
        assert_eq!(fs::read_to_string(dir.join("old.png")).unwrap(), "png");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn show_image_rejects_huge_files_and_marker_breaking_names() {
        let dir = tmp("img");
        let cancel = AtomicBool::new(false);
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let big = fs::File::create(dir.join("big.png")).unwrap();
        big.set_len(MAX_IMAGE_BYTES + 1).unwrap();
        drop(big);
        let r = run("show_image", &json!({"path": "big.png"}), &ctx);
        assert!(r.contains("too large"), "{r}");
        fs::write(dir.join("a]b.png"), "png").unwrap();
        let r = run("show_image", &json!({"path": "a]b.png"}), &ctx);
        assert!(r.starts_with("ERROR") && r.contains("']'"), "{r}");
        fs::write(dir.join("ok.png"), "png").unwrap();
        let r = run("show_image", &json!({"path": "ok.png"}), &ctx);
        assert!(r.starts_with("[MEDIA:"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[test]
    fn glob_and_grep_do_not_follow_junction_loops() {
        let dir = tmp("junction");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/a.txt"), "needle").unwrap();
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.join("loop"))
            .arg(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success() && dir.join("loop").is_dir(), "mklink /J failed");
        let cancel = AtomicBool::new(false);
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        let r = run("glob", &json!({"pattern": "**/*.txt"}), &ctx);
        assert_eq!(r, "sub/a.txt");
        // rg, якщо є, або власний обхід — в обох випадках один збіг
        let r = run("grep", &json!({"pattern": "needle"}), &ctx);
        assert_eq!(r.lines().count(), 1, "{r}");
        fs::remove_dir(dir.join("loop")).ok();
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn multi_edit_reports_lines_and_rejects_noop() {
        let dir = tmp("medit");
        let cancel = AtomicBool::new(false);
        let ctx = ToolCtx { cwd: &dir, cancel: &cancel, snap: None };
        fs::write(dir.join("f.txt"), "один\nдва\nтри\n").unwrap();
        let r = run("multi_edit", &json!({"path": "f.txt", "edits": [
            {"old_text": "три", "new_text": "3"},
            {"old_text": "два", "new_text": "2"}
        ]}), &ctx);
        assert!(r.ends_with("at line(s) 3, 2"), "{r}");
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "один\n2\n3\n");
        let r = run("multi_edit", &json!({"path": "f.txt", "edits": [{"old_text": "один", "new_text": "один"}]}), &ctx);
        assert!(r.starts_with("ERROR") && r.contains("unchanged"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[test]
    fn bash_start_keeps_background_process_alive() {
        // підказка таймауту радить `start` для серверів — такий процес не можна вбивати після повернення
        let dir = tmp("bgjob");
        let cancel = AtomicBool::new(false);
        let r = run_shell(
            "start \"\" /b cmd /c \"ping -n 3 127.0.0.1 >nul & echo alive> survived.txt\"",
            &dir,
            Duration::from_secs(30),
            &cancel,
        );
        assert!(!r.contains("TIMEOUT"), "{r}");
        let t = Instant::now();
        while !dir.join("survived.txt").exists() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(dir.join("survived.txt").exists(), "background process was killed when bash returned");
        fs::remove_dir_all(&dir).ok();
    }
}
