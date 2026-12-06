//! Автопошук локальних OpenAI-сумісних серверів: «підключення в один клік».
//! Паралельно опитує `{base}/models` у бекендів із конфігу та на типових портах.
use crate::config::{BackendKind, Config};
use std::sync::mpsc;
use std::time::Duration;

/// Типові локальні сервери: (назва, порт).
pub const KNOWN: &[(&str, u16)] = &[
    ("llama.cpp", 8080),
    ("Ollama", 11434),
    ("LM Studio", 1234),
    ("llama-swap", 9292),
    ("vLLM", 8000),
    ("KoboldCpp", 5001),
    ("text-generation-webui", 5000),
    ("Jan", 1337),
    ("LocalAI", 8081),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub name: String,
    pub base: String,
    /// Надсилати API-ключ: лише налаштованому `api.base_url`, а не кожному порту, що відповів.
    pub send_key: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub base: String,
    pub models: Vec<String>,
}

fn norm(base: &str) -> String {
    base.trim().trim_end_matches('/').replace("://localhost", "://127.0.0.1")
}

/// Список адрес для перевірки: поточний API, бекенди з конфігу, потім типові порти. Без дублів.
pub fn candidates(cfg: &Config) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let cur = norm(&cfg.api.base_url);
    let mut push = |name: String, base: String| {
        let base = norm(&base);
        if !base.is_empty() && !out.iter().any(|c| c.base == base) {
            out.push(Candidate { name, send_key: base == cur, base });
        }
    };
    for b in cfg.backends.iter().filter(|b| b.kind != BackendKind::App && !b.url.is_empty()) {
        push(b.name.clone(), b.api_base());
    }
    for (name, port) in KNOWN {
        push(name.to_string(), format!("http://127.0.0.1:{port}/v1"));
    }
    if !out.iter().any(|c| c.base == cur) {
        out.insert(0, Candidate { name: l!("current", "поточний").into(), base: cur, send_key: true });
    }
    out
}

/// Розібрати відповідь `/models` (OpenAI: data[].id; Ollama /api/tags: models[].name).
pub fn parse_models(v: &serde_json::Value) -> Option<Vec<String>> {
    if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
        return Some(arr.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect());
    }
    if let Some(arr) = v.get("models").and_then(|d| d.as_array()) {
        return Some(arr.iter().filter_map(|m| m["name"].as_str().or(m["model"].as_str()).map(String::from)).collect());
    }
    None
}

pub fn probe(c: &Candidate, key: &str) -> Option<Found> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(350)).timeout(Duration::from_millis(2500)).build();
    let mut req = agent.get(&format!("{}/models", c.base));
    if c.send_key && !key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    let v: serde_json::Value = req.call().ok()?.into_json().ok()?;
    let models = parse_models(&v)?;
    Some(Found { name: c.name.clone(), base: c.base.clone(), models })
}

/// Паралельне опитування; порядок результату — як у кандидатів.
pub fn scan(cands: Vec<Candidate>, key: String) -> Vec<Found> {
    let (tx, rx) = mpsc::channel();
    let n = cands.len();
    for (i, c) in cands.into_iter().enumerate() {
        let tx = tx.clone();
        let key = key.clone();
        std::thread::spawn(move || {
            let _ = tx.send((i, probe(&c, &key)));
        });
    }
    drop(tx);
    let mut res: Vec<(usize, Found)> = rx.iter().take(n).filter_map(|(i, f)| f.map(|f| (i, f))).collect();
    res.sort_by_key(|(i, _)| *i);
    res.into_iter().map(|(_, f)| f).collect()
}

/// Яку модель взяти на сервері: поточну сесії, якщо вона там є, інакше першу «не embedding».
pub fn pick_model(found: &Found, current: &str) -> Option<String> {
    if found.models.iter().any(|m| m == current) {
        return Some(current.to_string());
    }
    found.models.iter().find(|m| !m.to_lowercase().contains("embed")).or(found.models.first()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn parses_openai_and_ollama_lists() {
        let v = serde_json::json!({"data":[{"id":"qwen"},{"id":"lfm"}]});
        assert_eq!(parse_models(&v).unwrap(), vec!["qwen", "lfm"]);
        let v = serde_json::json!({"models":[{"name":"llama3:8b"}]});
        assert_eq!(parse_models(&v).unwrap(), vec!["llama3:8b"]);
        assert!(parse_models(&serde_json::json!({"x":1})).is_none());
    }

    #[test]
    fn candidates_are_unique_and_include_current() {
        let mut cfg = Config::default();
        cfg.api.base_url = "http://localhost:7777/v1/".into();
        let c = candidates(&cfg);
        assert_eq!(c[0].base, "http://127.0.0.1:7777/v1");
        let mut bases: Vec<_> = c.iter().map(|c| c.base.clone()).collect();
        let n = bases.len();
        bases.dedup();
        bases.sort();
        bases.dedup();
        assert_eq!(bases.len(), n, "дублікати адрес");
        assert!(c.iter().any(|c| c.base.ends_with(":11434/v1")));
    }

    #[test]
    fn api_key_goes_only_to_configured_base() {
        let mut cfg = Config::default();
        cfg.api.base_url = "http://localhost:11434/v1".into();
        let c = candidates(&cfg);
        let keyed: Vec<_> = c.iter().filter(|c| c.send_key).map(|c| c.base.as_str()).collect();
        assert_eq!(keyed, vec!["http://127.0.0.1:11434/v1"]);
        // ключ не йде на чужий порт навіть під час скану
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for s in l.incoming().take(2) {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_lowercase().contains("authorization: bearer secret"));
                let body = r#"{"data":[{"id":"m"}]}"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let base = format!("http://127.0.0.1:{port}/v1");
        assert_eq!(scan(vec![Candidate { name: "other".into(), base: base.clone(), send_key: false }], "secret".into()).len(), 1);
        assert!(!rx.recv().unwrap(), "ключ надіслано чужому серверу");
        assert_eq!(scan(vec![Candidate { name: "cur".into(), base, send_key: true }], "secret".into()).len(), 1);
        assert!(rx.recv().unwrap(), "поточному серверу ключ потрібен");
    }

    #[test]
    fn pick_prefers_current_and_skips_embeddings() {
        let f = Found { name: "x".into(), base: "b".into(), models: vec!["nomic-embed".into(), "qwen".into()] };
        assert_eq!(pick_model(&f, "zzz").as_deref(), Some("qwen"));
        assert_eq!(pick_model(&f, "nomic-embed").as_deref(), Some("nomic-embed"));
    }

    #[test]
    fn scan_finds_live_server_and_skips_dead() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = r#"{"data":[{"id":"mock-model"}]}"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        // мертвий порт: прив'язати й одразу закрити
        let dead = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let cands = vec![
            Candidate { name: "dead".into(), base: format!("http://127.0.0.1:{dead}/v1"), send_key: false },
            Candidate { name: "live".into(), base: format!("http://127.0.0.1:{port}/v1"), send_key: false },
        ];
        let t = std::time::Instant::now();
        let found = scan(cands, String::new());
        assert!(t.elapsed() < Duration::from_secs(3));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "live");
        assert_eq!(found[0].models, vec!["mock-model"]);
    }
}
