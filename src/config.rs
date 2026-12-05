use crate::openai::Message;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// рівень мислення: передається як reasoning_effort у v1 API
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThinkingLevel {
    None,
    Low,
    Medium,
    High,
}

impl ThinkingLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            ThinkingLevel::None => "none",
            ThinkingLevel::Low => "low",
            ThinkingLevel::Medium => "medium",
            ThinkingLevel::High => "high",
        }
    }
    pub fn all() -> [ThinkingLevel; 4] {
        [
            ThinkingLevel::None,
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ]
    }
    pub fn label(&self) -> &'static str {
        match self {
            ThinkingLevel::None => "Немислення (швидше)",
            ThinkingLevel::Low => "Низьке",
            ThinkingLevel::Medium => "Середнє",
            ThinkingLevel::High => "Високе (глибше)",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// API-підключення (окремо від сесій — задається в налаштуваннях)
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ApiSettings {
    pub base_url: String,
    pub api_key: String,
}

impl Default for ApiSettings {
    fn default() -> Self {
        ApiSettings {
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key: String::new(),
        }
    }
}

/// Сесія: своя модель, рівень мислення та історія
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Session {
    pub id: u32,
    pub name: String,
    pub model: String,
    pub thinking: ThinkingLevel,
    #[serde(default)]
    pub history: Vec<Message>,
}

impl Session {
    pub fn new(id: u32, name: &str, model: &str) -> Session {
        Session {
            id,
            name: name.into(),
            model: model.into(),
            thinking: ThinkingLevel::Medium,
            history: Vec::new(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Config {
    pub api: ApiSettings,
    pub max_steps: u32,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub active: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            api: ApiSettings::default(),
            max_steps: 20,
            mcp_servers: Vec::new(),
            sessions: vec![Session::new(1, "Робоче", "local-model")],
            active: 0,
        }
    }
}

impl Config {
    pub fn active_session(&self) -> Option<&Session> {
        self.sessions.get(self.active.min(self.sessions.len().saturating_sub(1)))
    }
    pub fn active_session_mut(&mut self) -> Option<&mut Session> {
        let i = self.active.min(self.sessions.len().saturating_sub(1));
        self.sessions.get_mut(i)
    }
    pub fn add_session(&mut self, name: &str, model: &str) -> usize {
        let id = self.sessions.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.sessions.push(Session::new(id, name, model));
        self.sessions.len() - 1
    }
    pub fn remove_session(&mut self, idx: usize) {
        if self.sessions.len() > 1 && idx < self.sessions.len() {
            self.sessions.remove(idx);
            if self.active >= self.sessions.len() {
                self.active = self.sessions.len() - 1;
            }
        }
    }
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MK-Harness").join("config.json")
}

/// Сирий JSON: підтримує і формат v1 (base_url/model у корені), і v2 (api/sessions).
#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    api: Option<ApiSettings>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    thinking: Option<ThinkingLevel>,
    #[serde(default)]
    max_steps: Option<u32>,
    #[serde(default)]
    mcp_servers: Vec<McpServer>,
    #[serde(default)]
    sessions: Vec<Session>,
    #[serde(default)]
    active: usize,
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Config, D::Error> {
        let raw = Raw::deserialize(d)?;
        let mut cfg = Config::default();
        if let Some(api) = raw.api {
            cfg.api = api;
        }
        if let Some(u) = raw.base_url {
            cfg.api.base_url = u;
        }
        if let Some(k) = raw.api_key {
            cfg.api.api_key = k;
        }
        cfg.max_steps = raw.max_steps.unwrap_or(20);
        cfg.mcp_servers = raw.mcp_servers;
        if raw.sessions.is_empty() {
            // міграція v1 → v2: старі model/thinking — у першу (дефолтну) сесію
            let model = raw.model.unwrap_or_else(|| "local-model".into());
            let s = &mut cfg.sessions[0];
            s.model = model;
            if let Some(t) = raw.thinking {
                s.thinking = t;
            }
        } else {
            cfg.sessions = raw.sessions;
        }
        cfg.active = raw.active.min(cfg.sessions.len().saturating_sub(1));
        Ok(cfg)
    }
}

impl Config {
    pub fn load() -> Config {
        let path = config_path();
        fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Config>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = config_path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_one_session() {
        let c = Config::default();
        assert_eq!(c.sessions.len(), 1);
        assert!(c.api.base_url.ends_with("/v1"));
        assert_eq!(c.active_session().unwrap().name, "Робоче");
    }

    #[test]
    fn legacy_v1_config_migrates() {
        let legacy = r#"{
            "base_url":"http://old:1234/v1","api_key":"k",
            "model":"qwen-local","thinking":"High","max_steps":7,
            "mcp_servers":[{"name":"fs","command":"mcp-fs","args":["."]}]
        }"#;
        let c: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(c.api.base_url, "http://old:1234/v1");
        assert_eq!(c.api.api_key, "k");
        assert_eq!(c.max_steps, 7);
        assert_eq!(c.sessions.len(), 1);
        assert_eq!(c.sessions[0].model, "qwen-local");
        assert_eq!(c.sessions[0].thinking, ThinkingLevel::High);
        assert_eq!(c.mcp_servers.len(), 1);
    }

    #[test]
    fn session_add_remove_and_active() {
        let mut c = Config::default();
        let i = c.add_session("Дослідження", "llama3");
        assert_eq!(c.sessions[i].model, "llama3");
        c.active = i;
        c.remove_session(0);
        assert_eq!(c.sessions.len(), 1);
        assert!(c.active_session().is_some());
        // остання сесія не видаляється
        c.remove_session(0);
        assert_eq!(c.sessions.len(), 1);
    }

    #[test]
    fn v2_roundtrip_keeps_sessions_and_history() {
        let mut c = Config::default();
        c.add_session("S2", "m2");
        c.sessions[0].history.push(Message::user("hi"));
        let s = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(back.sessions.len(), 2);
        assert_eq!(back.sessions[1].model, "m2");
        assert_eq!(back.sessions[0].history.len(), 1);
        assert_eq!(back.sessions[0].history[0].content.as_text(), "hi");
    }
}
