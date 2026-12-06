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
            st.detail = "застосунок".into();
        }
        BackendKind::Ollama => {
            let Some(tags) = get_json(&format!("{base}/api/tags"), 900) else {
                st.detail = "не запущено".into();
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
            st.detail = if st.loaded.is_empty() { format!("{} моделей · нічого не завантажено", st.models.len()) } else { "модель у пам'яті".into() };
        }
        BackendKind::OpenAi => {
            let health = agent(900).get(&format!("{base}/health")).call();
            let ok = match &health {
                Ok(_) => true,
                // llama.cpp під час завантаження відповідає 503 — сервер живий
                Err(ureq::Error::Status(503, _)) => {
                    st.detail = "завантажує модель…".into();
                    true
                }
                Err(_) => false,
            };
            if !ok {
                st.detail = "не запущено".into();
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
                    None => format!("онлайн · {} моделей", st.models.len()),
                };
            }
        }
    }
    st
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
        return Err("команда старту не задана".into());
    }
    let cmd = start_command(b, preset, force);
    let title = b.name.replace('"', "");
    let line = if b.console { format!("/c start \"{title}\" cmd /k \"{cmd}\"") } else { format!("/c start \"\" {cmd}") };
    spawn_cmd(&line, true).map_err(|e| format!("не вдалося запустити {}: {e}", b.name))
}

/// Зупинити: stop-скрипт (тихо) або, для Ollama, вивантажити всі моделі.
pub fn stop(b: &Backend) -> Result<String, String> {
    if b.kind == BackendKind::Ollama {
        return ollama_unload_all(b);
    }
    if b.stop.trim().is_empty() {
        return Err("команда зупинки не задана".into());
    }
    spawn_cmd(&format!("/c \"{}\"", b.stop.trim()), false)?;
    Ok(format!("{}: зупиняю…", b.name))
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
    Ok(format!("Ollama: {model} завантажено"))
}

/// Ollama: вивантажити всі моделі (звільнити VRAM).
pub fn ollama_unload_all(b: &Backend) -> Result<String, String> {
    let base = b.url.trim_end_matches('/');
    let ps = get_json(&format!("{base}/api/ps"), 3000).ok_or("Ollama не відповідає")?;
    let names: Vec<String> = ps["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str().map(String::from)).collect();
    if names.is_empty() {
        return Ok("Ollama: нічого не завантажено".into());
    }
    for n in &names {
        let _ = agent(30_000).post(&format!("{base}/api/generate")).send_json(json!({"model": n, "keep_alive": 0}));
    }
    Ok(format!("Ollama: вивантажено {}", names.join(", ")))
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
