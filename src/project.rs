//! Контекст проєкту: AGENTS.md і скайли (у стилі pi — у промпт іде лише
//! «ім'я: опис», сам SKILL.md агент читає тулом `read`, коли потрібно).
use std::fs;
use std::path::{Path, PathBuf};

/// Максимум символів AGENTS.md у системному промпті.
pub const AGENTS_CAP: usize = 3000;

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub global: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectInfo {
    pub cwd: PathBuf,
    /// (файл, вміст обрізаний до AGENTS_CAP, повна довжина)
    pub agents: Option<(PathBuf, String, usize)>,
    pub skills: Vec<Skill>,
}

impl ProjectInfo {
    pub fn scan(cwd: &Path) -> ProjectInfo {
        ProjectInfo { cwd: cwd.to_path_buf(), agents: read_agents(cwd), skills: find_skills(cwd) }
    }
}

pub fn global_skills_dir() -> PathBuf {
    crate::config::data_dir().join("skills")
}

/// AGENTS.md (або CLAUDE.md як запасний варіант) з кореня проєкту.
pub fn read_agents(cwd: &Path) -> Option<(PathBuf, String, usize)> {
    for name in ["AGENTS.md", "CLAUDE.md", ".mk/AGENTS.md"] {
        let p = cwd.join(name);
        if let Ok(s) = fs::read_to_string(&p) {
            let s = s.trim().to_string();
            if s.is_empty() {
                continue;
            }
            let full = s.chars().count();
            let text = if full > AGENTS_CAP {
                let t: String = s.chars().take(AGENTS_CAP).collect();
                format!("{t}\n…[truncated; read {name} for the rest]")
            } else {
                s
            };
            return Some((p, text, full));
        }
    }
    None
}

/// Скайли: `<cwd>/.mk/skills/*/SKILL.md` + глобальні `%APPDATA%/MK-Harness/skills/*/SKILL.md`.
pub fn find_skills(cwd: &Path) -> Vec<Skill> {
    let mut out = Vec::new();
    for (dir, global) in [(cwd.join(".mk").join("skills"), false), (global_skills_dir(), true)] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut items: Vec<_> = rd.flatten().filter(|e| e.path().join("SKILL.md").is_file()).collect();
        items.sort_by_key(|e| e.file_name());
        for e in items {
            let path = e.path().join("SKILL.md");
            let text = fs::read_to_string(&path).unwrap_or_default();
            let (name, description) = parse_skill(&text, &e.file_name().to_string_lossy());
            if !out.iter().any(|s: &Skill| s.name == name) {
                out.push(Skill { name, description, path, global });
            }
        }
    }
    out
}

/// Ім'я та опис: frontmatter (`name:`/`description:`) або перший змістовний рядок.
pub fn parse_skill(text: &str, fallback: &str) -> (String, String) {
    let mut name = fallback.to_string();
    let mut desc = String::new();
    let mut lines = text.lines();
    if text.trim_start().starts_with("---") {
        lines.next();
        for l in lines.by_ref() {
            let l = l.trim();
            if l == "---" {
                break;
            }
            if let Some(v) = l.strip_prefix("name:") {
                name = v.trim().trim_matches('"').to_string();
            } else if let Some(v) = l.strip_prefix("description:") {
                desc = v.trim().trim_matches('"').to_string();
            }
        }
    }
    if desc.is_empty() {
        desc = lines
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("---"))
            .unwrap_or("")
            .to_string();
    }
    (name, desc.chars().take(140).collect())
}

/// Шаблон AGENTS.md для нового проєкту.
pub const AGENTS_TEMPLATE: &str = "# Інструкції для агента\n\n\
## Проєкт\n- Що це: \n- Стек: \n\n\
## Команди\n- Збірка: \n- Тести: \n- Запуск: \n\n\
## Правила\n- Коротко: стиль коду, заборони, на що звертати увагу.\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_and_agents_are_discovered() {
        let dir = std::env::temp_dir().join("mk_project_scan");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".mk/skills/run-tests")).unwrap();
        fs::write(
            dir.join(".mk/skills/run-tests/SKILL.md"),
            "---\nname: run-tests\ndescription: cargo test with filters\n---\n# body",
        )
        .unwrap();
        fs::write(dir.join("AGENTS.md"), "x".repeat(AGENTS_CAP + 50)).unwrap();
        let info = ProjectInfo::scan(&dir);
        let s = info.skills.iter().find(|s| s.name == "run-tests").expect("skill");
        assert_eq!(s.description, "cargo test with filters");
        let (_, text, full) = info.agents.unwrap();
        assert_eq!(full, AGENTS_CAP + 50);
        assert!(text.contains("truncated"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn skill_without_frontmatter_uses_first_line() {
        let (n, d) = parse_skill("# Title\n\nDeploys to staging.\n", "deploy");
        assert_eq!((n.as_str(), d.as_str()), ("deploy", "Deploys to staging."));
    }
}
