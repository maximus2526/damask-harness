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

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub thinking: ThinkingLevel,
    pub max_steps: u32,
    pub mcp_servers: Vec<McpServer>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key: String::new(),
            model: "local-model".into(),
            thinking: ThinkingLevel::Medium,
            max_steps: 20,
            mcp_servers: Vec::new(),
        }
    }
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MK-Harness").join("config.json")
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
    fn defaults_are_valid() {
        let c = Config::default();
        assert!(c.base_url.ends_with("/v1"));
        assert_eq!(c.thinking, ThinkingLevel::Medium);
        assert!(c.mcp_servers.is_empty());
    }

    #[test]
    fn thinking_roundtrips_json() {
        let c = Config {
            thinking: ThinkingLevel::High,
            mcp_servers: vec![McpServer {
                name: "fs".into(),
                command: "mcp-server-filesystem".into(),
                args: vec![".".into()],
            }],
            ..Default::default()
        };
        let s = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(back.thinking, ThinkingLevel::High);
        assert_eq!(back.mcp_servers.len(), 1);
        assert_eq!(back.mcp_servers[0].command, "mcp-server-filesystem");
    }
}
