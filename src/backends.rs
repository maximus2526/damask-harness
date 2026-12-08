//! Керування локальними серверами моделей: статус, старт/стоп, Ollama load/unload.
//! Старт іде через ваші ж .cmd-скрипти (з guard-gpu, пресетами, логами в консолі).
use crate::config::{Backend, BackendKind};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct BackendStatus {
    pub online: bool,
    /// Моделі, доступні на сервері.
    pub models: Vec<String>,
    /// Завантажені у VRAM/RAM: (ім'я, байти VRAM).
    pub loaded: Vec<(String, u64)>,
    pub detail: String,
}

fn agent(ms: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_millis(ms)).build()
}

fn get_json(url: &str, ms: u64) -> Option<Value> {
    agent(ms).get(url).call().ok()?.into_json().ok()
}

/// Опитати сервер (короткі таймаути — викликається з фонового потоку).
pub fn probe(b: &Backend) -> BackendStatus {
    let base = b.url.trim_end_matches('/');
    let mut st = BackendStatus::default();
    match b.kind {
        BackendKind::App => {
            st.detail = l!("app", "застосунок").into();
        }
        BackendKind::Ollama => {
            let Some(tags) = get_json(&format!("{base}/api/tags"), 900) else {
                st.detail = l!("not running", "не запущено").into();
                return st;
            };
            st.online = true;
            st.models = tags["models"].as_array().map(|a| a.iter().filter_map(|m| m["name"].as_str().map(String::from)).collect()).unwrap_or_default();
            if let Some(ps) = get_json(&format!("{base}/api/ps"), 900) {
                st.loaded = ps["models"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|m| Some((m["name"].as_str()?.to_string(), m["size_vram"].as_u64().unwrap_or(0)))).collect())
                    .unwrap_or_default();
            }
            st.detail = if st.loaded.is_empty() { lf!("{} models · nothing loaded", "{} моделей · нічого не завантажено", st.models.len()) } else { l!("model in memory", "модель у пам'яті").into() };
        }
        BackendKind::OpenAi => {
            let health = agent(900).get(&format!("{base}/health")).call();
            let ok = match &health {
                Ok(_) => true,
                // llama.cpp під час завантаження відповідає 503 — сервер живий
                Err(ureq::Error::Status(503, _)) => {
                    st.detail = l!("loading model…", "завантажує модель…").into();
                    true
                }
                // сервер відповів, але без /health (404, 401…: LM Studio, vLLM з ключем тощо) —
                // живий, якщо віддає список моделей
                Err(ureq::Error::Status(_, _)) => get_json(&format!("{base}/v1/models"), 1500).is_some(),
                Err(_) => false,
            };
            if !ok {
                st.detail = l!("not running", "не запущено").into();
                return st;
            }
            st.online = true;
            if let Ok(r) = health {
                if let Ok(h) = r.into_json::<Value>() {
                    if let Some(m) = h["model"].as_str().filter(|m| !m.is_empty()) {
                        st.loaded.push((m.to_string(), 0));
                    }
                }
            }
            // llama-swap: які моделі зараз запущені
            if let Some(run) = get_json(&format!("{base}/running"), 900) {
                for m in run["running"].as_array().into_iter().flatten() {
                    if let Some(n) = m["model"].as_str() {
                        if !st.loaded.iter().any(|(x, _)| x == n) {
                            st.loaded.push((n.to_string(), 0));
                        }
                    }
                }
            }
            if let Some(models) = get_json(&format!("{base}/v1/models"), 1500) {
                st.models = models["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect()).unwrap_or_default();
            }
            if st.detail.is_empty() {
                st.detail = match st.loaded.first() {
                    Some((m, _)) => short_model(m),
                    None => lf!("online · {} models", "онлайн · {} моделей", st.models.len()),
                };
            }
        }
    }
    st
}

/// Опитати всі бекенди. Кілька серверів можуть ділити один порт (Damask Engine і PolyStrata — 8080):
/// тоді «онлайн» лише той, чия тека є в командному рядку процесу, що слухає порт.
pub fn probe_all(list: &[Backend]) -> Vec<BackendStatus> {
    let mut st: Vec<BackendStatus> = list.iter().map(probe).collect();
    let mut seen: Vec<String> = Vec::new();
    for i in 0..list.len() {
        let url = list[i].url.trim_end_matches('/').to_lowercase();
        if list[i].kind != BackendKind::OpenAi || !st[i].online || seen.contains(&url) {
            continue;
        }
        seen.push(url.clone());
        let group: Vec<usize> = (0..list.len()).filter(|&j| list[j].kind == BackendKind::OpenAi && st[j].online && list[j].url.trim_end_matches('/').to_lowercase() == url).collect();
        if group.len() < 2 {
            continue;
        }
        let Some(cmdline) = port_of(&url).and_then(owner_cmdline) else { continue };
        let owners: Vec<usize> = group.iter().copied().filter(|&j| install_root(&list[j]).map(|r| has_root(&cmdline, &r)).unwrap_or(false)).collect();
        if owners.len() == 1 {
            let owner = &list[owners[0]].name;
            for &j in &group {
                if j != owners[0] {
                    st[j] = BackendStatus { detail: lf!("not running · port taken by {owner}", "не запущено · порт зайняв {owner}"), ..Default::default() };
                }
            }
        }
    }
    st
}

/// Чи згадано теку `root` у командному рядку як цілу теку (а не префікс «d:\\polystrata-data»).
fn has_root(cmdline: &str, root: &str) -> bool {
    cmdline.match_indices(root).any(|(i, _)| matches!(cmdline[i + root.len()..].chars().next(), None | Some('\\' | '/' | '"' | ' ' | '\n')))
}

fn port_of(url: &str) -> Option<u16> {
    let host = url.split("://").nth(1).unwrap_or(url);
    let hp = host.split('/').next()?;
    hp.rsplit_once(':').and_then(|(_, p)| p.parse().ok())
}

/// Тека встановлення бекенда (як є, без зміни регістру) — з команди старту.
pub fn script_root(b: &Backend) -> Option<std::path::PathBuf> {
    let cmd = b.start.trim();
    let path = if let Some(rest) = cmd.strip_prefix('"') { rest.split('"').next()? } else { cmd.split_whitespace().next()? };
    let mut dir = std::path::Path::new(path).parent()?;
    if dir.file_name().map(|n| matches!(n.to_string_lossy().to_lowercase().as_str(), "win" | "bin" | "scripts")).unwrap_or(false) {
        dir = dir.parent()?;
    }
    Some(dir.to_path_buf())
}

/// Тека встановлення бекенда — з команди старту: тека скрипта, без кінцевого `win`/`bin`.
pub fn install_root(b: &Backend) -> Option<String> {
    let s = script_root(b)?.to_string_lossy().to_lowercase();
    // «D:\» чи порожньо — надто загально, щоб щось розрізнити
    (s.len() > 3).then_some(s)
}

/// Командні рядки процесу, що слухає порт, і двох його батьків (lowercase). Кешується за PID.
fn owner_cmdline(port: u16) -> Option<String> {
    #[cfg(windows)]
    {
        use std::collections::HashMap;
        use std::os::windows::process::CommandExt;
        use std::sync::{Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<HashMap<u32, (std::time::Instant, String)>>> = OnceLock::new();
        let out = Command::new("netstat").args(["-ano", "-p", "tcp"]).creation_flags(crate::tools::CREATE_NO_WINDOW).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let pid: u32 = text.lines().find_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // стан «LISTENING» локалізований — орієнтуємось на порожню віддалену адресу
            let listen = f.len() >= 5 && f[0] == "TCP" && matches!(f[2], "0.0.0.0:0" | "[::]:0");
            (listen && f[1].ends_with(&format!(":{port}"))).then(|| f[4].parse().ok()).flatten()
        })?;
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        // PID на Windows перевикористовуються — кеш живе недовго
        if let Some((t, c)) = cache.lock().ok()?.get(&pid) {
            if t.elapsed() < std::time::Duration::from_secs(20) {
                return Some(c.clone());
            }
        }
        let script = format!(
            "$p=Get-CimInstance Win32_Process -Filter 'ProcessId={pid}'; $o=@(); for($i=0;$i -lt 3 -and $p;$i++){{ $o+=[string]$p.CommandLine; $o+=[string]$p.ExecutablePath; $p=Get-CimInstance Win32_Process -Filter \"ProcessId=$($p.ParentProcessId)\" }}; $o -join \"`n\""
        );
        let out = Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).creation_flags(crate::tools::CREATE_NO_WINDOW).output().ok()?;
        let cl = String::from_utf8_lossy(&out.stdout).to_lowercase();
        if cl.trim().is_empty() {
            return None;
        }
        cache.lock().ok()?.insert(pid, (std::time::Instant::now(), cl.clone()));
        Some(cl)
    }
    #[cfg(not(windows))]
    {
        let _ = port;
        None
    }
}

fn short_model(m: &str) -> String {
    let base = m.rsplit(['/', '\\']).next().unwrap_or(m);
    base.trim_end_matches(".gguf").to_string()
}

/// Підставити пресет у команду старту.
pub fn start_command(b: &Backend, preset: Option<&str>, force: bool) -> String {
    let mut cmd = b.start.replace("{preset}", preset.unwrap_or("")).trim().to_string();
    if force {
        cmd.push_str(" --force");
    }
    cmd
}

/// Запустити сервер/застосунок. Консольні — у новому видимому вікні (живі логи).
pub fn start(b: &Backend, preset: Option<&str>, force: bool) -> Result<(), String> {
    if b.start.trim().is_empty() {
        return Err(l!("start command is not set", "команда старту не задана").into());
    }
    let cmd = start_command(b, preset, force);
    let title = b.name.replace('"', "");
    let line = if b.console { console_line(&title, &cmd) } else { format!("/c start \"\" {cmd}") };
    spawn_cmd(&line, true).map_err(|e| lf!("failed to start {}: {e}", "не вдалося запустити {}: {e}", b.name))
}

/// Аргументи для `cmd.exe`: `/c start "title" cmd /k "<cmd>"`. Зовнішній cmd бачив лапки команди навиворіт
/// (`""C:\a & b\x.cmd" p"` — шлях поза лапками), тож `&`, `^`, `|` у шляху ламали запуск.
/// Тому для зовнішнього cmd екрануємо `^` усі лапки і спецсимволи: він знімає `^`,
/// а внутрішньому `cmd /k` дістається рівно `"<cmd>"`, як і раніше.
fn console_line(title: &str, cmd: &str) -> String {
    let mut esc = String::with_capacity(cmd.len() + 8);
    for ch in cmd.chars() {
        if matches!(ch, '"' | '&' | '|' | '<' | '>' | '^' | '(' | ')') {
            esc.push('^');
        }
        esc.push(ch);
    }
    format!("/c start \"{title}\" cmd /k ^\"{esc}^\"")
}

/// Зупинити: stop-скрипт (тихо) або, для Ollama, вивантажити всі моделі.
pub fn stop(b: &Backend) -> Result<String, String> {
    if b.kind == BackendKind::Ollama {
        return ollama_unload_all(b);
    }
    if b.stop.trim().is_empty() {
        return Err(l!("stop command is not set", "команда зупинки не задана").into());
    }
    spawn_cmd(&format!("/c \"{}\"", b.stop.trim()), false)?;
    Ok(lf!("{}: stopping…", "{}: зупиняю…", b.name))
}

fn spawn_cmd(line: &str, _visible: bool) -> Result<(), String> {
    let mut c = Command::new("cmd.exe");
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.raw_arg(line);
        // сам cmd /c — без вікна; `start` відкриває власне вікно для консольних серверів
        c.creation_flags(crate::tools::CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    c.arg(line);
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Ollama: завантажити модель у пам'ять (keep_alive 30 хв).
pub fn ollama_load(b: &Backend, model: &str) -> Result<String, String> {
    agent(180_000)
        .post(&format!("{}/api/generate", b.url.trim_end_matches('/')))
        .send_json(json!({"model": model, "keep_alive": "30m"}))
        .map_err(|e| format!("Ollama load: {e}"))?;
    Ok(lf!("Ollama: {model} loaded", "Ollama: {model} завантажено"))
}

/// Ollama: вивантажити всі моделі (звільнити VRAM).
pub fn ollama_unload_all(b: &Backend) -> Result<String, String> {
    let base = b.url.trim_end_matches('/');
    let ps = get_json(&format!("{base}/api/ps"), 3000).ok_or(l!("Ollama is not responding", "Ollama не відповідає"))?;
    let names: Vec<String> = ps["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str().map(String::from)).collect();
    if names.is_empty() {
        return Ok(l!("Ollama: nothing loaded", "Ollama: нічого не завантажено").into());
    }
    for n in &names {
        let _ = agent(30_000).post(&format!("{base}/api/generate")).send_json(json!({"model": n, "keep_alive": 0}));
    }
    Ok(lf!("Ollama: unloaded {}", "Ollama: вивантажено {}", names.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_backends;

    #[test]
    fn preset_and_force_are_substituted() {
        let b = &default_backends()[0];
        let c = start_command(b, Some("iq4-64k"), true);
        assert!(c.ends_with("start-damask.cmd\" iq4-64k --force"), "{c}");
        let bonsai = default_backends().into_iter().find(|b| b.name.starts_with("Bonsai")).unwrap();
        assert!(!start_command(&bonsai, None, false).contains("{preset}"));
    }

    #[test]
    fn console_line_escapes_specials_for_outer_cmd() {
        let l = console_line("Damask", r#""C:\a & b\run.cmd" iq4 --force"#);
        assert_eq!(l, r#"/c start "Damask" cmd /k ^"^"C:\a ^& b\run.cmd^" iq4 --force^""#);
    }

    /// Зовнішній cmd має передати `start` рівно `"<cmd>"` — перевіряємо справжнім cmd через `echo` (без вікон).
    #[cfg(windows)]
    #[test]
    fn console_line_survives_real_cmd_parsing() {
        use std::os::windows::process::CommandExt;
        let cmd = r#""C:\a & b (x)\run.cmd" p1 && echo ok | more > nul"#;
        let line = console_line("T", cmd);
        let rest = line.strip_prefix(r#"/c start "T" cmd /k "#).unwrap();
        let out = Command::new("cmd.exe").raw_arg(format!("/d /c echo {rest}")).creation_flags(crate::tools::CREATE_NO_WINDOW).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), format!("\"{cmd}\""));
    }

    /// Сервер без /health (404), але з /v1/models — онлайн.
    #[test]
    fn server_without_health_is_online_via_models() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().take(4) {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = if req.starts_with("GET /v1/models ") { ("200 OK", r#"{"data":[{"id":"lm-model"}]}"#) } else { ("404 Not Found", r#"{"error":"Unexpected endpoint"}"#) };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let b = Backend { name: "lm".into(), kind: BackendKind::OpenAi, url: format!("http://127.0.0.1:{port}"), start: String::new(), stop: String::new(), console: false, presets: vec![] };
        let st = probe(&b);
        assert!(st.online, "{st:?}");
        assert_eq!(st.models, vec!["lm-model"]);
    }

    #[test]
    fn offline_backend_probe_is_fast_and_negative() {
        let b = Backend {
            name: "x".into(),
            kind: BackendKind::OpenAi,
            url: "http://127.0.0.1:1".into(),
            start: String::new(),
            stop: String::new(),
            console: false,
            presets: vec![],
        };
        let t = std::time::Instant::now();
        let st = probe(&b);
        assert!(!st.online);
        assert!(t.elapsed() < Duration::from_secs(3));
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[test]
    fn install_root_and_port() {
        let b = crate::config::default_backends();
        let damask = install_root(&b[0]).unwrap();
        assert!(damask.ends_with("damask-lean2"), "{damask}");
        assert_eq!(install_root(&b[1]).as_deref(), Some("d:\\polystrata"));
        // командний рядок Damask містить «c:\polystrata-data», але не «d:\polystrata»
        let cl = "python server.py --config c:\\users\\x\\desktop\\llms\\damask-lean\\data\\run.json c:\\polystrata-data\\models\\q.gguf";
        assert!(!cl.contains(&install_root(&b[1]).unwrap()));
        assert!(has_root("python c:\\x\\damask-lean\\data\\a.json", "c:\\x\\damask-lean"));
        assert!(!has_root("c:\\polystrata-data\\m.gguf", "c:\\polystrata"));
        assert_eq!(port_of("http://127.0.0.1:8080"), Some(8080));
        assert_eq!(port_of("http://localhost:9292/"), Some(9292));
    }
}
