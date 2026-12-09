//! Контекст проєкту: AGENTS.md і скайли (у стилі pi — у промпт іде лише
//! «ім'я: опис», сам SKILL.md агент читає тулом `read`, коли потрібно).
use serde::{Deserialize, Serialize};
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

/// Власна слеш-команда: `.damask/commands/<name>.md` (проєкт; старе `.mk/` теж читається) або `%APPDATA%/Damask Harness/commands/<name>.md`.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub body: String,
    pub global: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HookRule {
    pub tool: String,
    pub command: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct HooksConfig {
    pub pre_tool: Vec<HookRule>,
    pub post_tool: Vec<HookRule>,
}

/// Завантажити `.damask/hooks.json`; при відсутності чи помилці повертає порожній конфіг.
pub fn load_hooks(cwd: &Path) -> HooksConfig {
    let path = cwd.join(".damask").join("hooks.json");
    let Ok(text) = fs::read_to_string(path) else {
        return HooksConfig::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

/// Файл довіри до хуків: `{ "<тека проєкту>": <HooksConfig, який схвалив користувач> }`.
/// Хуки з щойно клонованого репозиторію не запускаються, доки користувач їх не схвалить;
/// будь-яка зміна hooks.json знову вимагає схвалення.
pub fn hooks_trust_file() -> PathBuf {
    crate::config::data_dir().join("trusted_hooks.json")
}

fn trust_key(cwd: &Path) -> String {
    cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()).to_string_lossy().to_string()
}

fn read_trust(store: &Path) -> std::collections::BTreeMap<String, HooksConfig> {
    fs::read_to_string(store).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Чи схвалив користувач саме ці хуки для цієї теки.
pub fn hooks_trusted(store: &Path, cwd: &Path, hooks: &HooksConfig) -> bool {
    read_trust(store).get(&trust_key(cwd)) == Some(hooks)
}

/// Запам'ятати схвалення хуків для теки.
pub fn trust_hooks(store: &Path, cwd: &Path, hooks: &HooksConfig) -> std::io::Result<()> {
    let mut map = read_trust(store);
    map.insert(trust_key(cwd), hooks.clone());
    if let Some(dir) = store.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(store, serde_json::to_string_pretty(&map).unwrap_or_default())
}

#[derive(Clone, Debug, Default)]
pub struct ProjectInfo {
    pub cwd: PathBuf,
    /// (файл, вміст обрізаний до AGENTS_CAP, повна довжина)
    pub agents: Option<(PathBuf, String, usize)>,
    pub skills: Vec<Skill>,
    pub commands: Vec<Command>,
    pub hooks: HooksConfig,
    /// Відносні шляхи файлів проєкту (для @-згадок), до FILES_CAP. Заповнюється у фоні.
    pub files: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl ProjectInfo {
    pub fn scan(cwd: &Path) -> ProjectInfo {
        let info = ProjectInfo {
            cwd: cwd.to_path_buf(),
            agents: read_agents(cwd),
            skills: find_skills(cwd),
            commands: find_commands(cwd),
            hooks: load_hooks(cwd),
            files: Default::default(),
        };
        // обхід тек може бути повільним (OneDrive, великі репо) — не блокуємо інтерфейс
        let (dir, slot) = (cwd.to_path_buf(), info.files.clone());
        std::thread::spawn(move || {
            let list = list_files(&dir, FILES_CAP);
            if let Ok(mut f) = slot.lock() {
                *f = list;
            }
        });
        info
    }
}

pub const FILES_CAP: usize = 5000;
/// Найбільший файл, що вставляється через @-згадку.
pub const MENTION_CAP: u64 = 60_000;
/// Маркери службових частин запиту (у бульбашці не показуються).
pub const ATTACHED_MARK: &str = "\n\n[Attached files]";
pub const COMMAND_MARK: &str = "\n\n[Command]";

const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "dist", "build", ".venv", "venv", "__pycache__", ".idea", ".vs", ".next", "out", "bin", "obj"];

pub fn global_commands_dir() -> PathBuf {
    crate::config::data_dir().join("commands")
}

/// Команди проєкту перекривають глобальні з тим самим ім'ям.
pub fn find_commands(cwd: &Path) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    for (dir, global) in [(cwd.join(".damask").join("commands"), false), (cwd.join(".mk").join("commands"), false), (global_commands_dir(), true)] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut items: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect();
        items.sort();
        for path in items {
            let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().to_lowercase().replace(' ', "-")) else { continue };
            if out.iter().any(|c| c.name == stem) {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap_or_default();
            let (_, description) = parse_skill(&text, &stem);
            out.push(Command { name: stem, description, body: strip_frontmatter(&text).trim().to_string(), global });
        }
    }
    out
}

fn strip_frontmatter(text: &str) -> &str {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            let after = &rest[end + 4..];
            return after.strip_prefix('\n').or_else(|| after.strip_prefix("\r\n")).unwrap_or(after);
        }
    }
    text
}

/// Підставити аргументи: $ARGUMENTS — увесь рядок, $1..$9 — слова. Без плейсхолдерів аргументи дописуються в кінець.
/// Один прохід по тілу: `$…` усередині підставлених аргументів не розгортається, `$10` лишається як є.
pub fn expand_command(body: &str, args: &str) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut out = String::with_capacity(body.len() + args.len());
    let mut used = false;
    let mut rest = body;
    while let Some(p) = rest.find('$') {
        out.push_str(&rest[..p]);
        let after = &rest[p + 1..];
        let b = after.as_bytes();
        if let Some(r) = after.strip_prefix("ARGUMENTS") {
            out.push_str(args);
            rest = r;
        } else if matches!(b.first(), Some(b'1'..=b'9')) && !b.get(1).is_some_and(u8::is_ascii_digit) {
            out.push_str(words.get((b[0] - b'1') as usize).copied().unwrap_or(""));
            rest = &after[1..];
        } else {
            out.push('$');
            rest = after;
            continue;
        }
        used = true;
    }
    out.push_str(rest);
    if !used && !args.is_empty() {
        out = format!("{body}\n\n{args}");
    }
    out
}

/// Файли проєкту (відносні шляхи через /), без службових і збіркових тек.
pub fn list_files(cwd: &Path, cap: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![cwd.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) && !(name.starts_with('.') && name != ".damask" && name != ".mk" && name != ".github") {
                    stack.push(e.path());
                }
            } else if ft.is_file() {
                if let Ok(r) = e.path().strip_prefix(cwd) {
                    out.push(r.to_string_lossy().replace('\\', "/"));
                    if out.len() >= cap {
                        return out;
                    }
                }
            }
        }
    }
    out.sort();
    out
}

/// Найкращі збіги для @-запиту: спершу за початком імені файлу, потім за входженням у шлях.
pub fn match_files<'a>(files: &'a [String], q: &str, n: usize) -> Vec<&'a String> {
    let q = q.to_lowercase();
    let mut scored: Vec<(u8, usize, &String)> = files
        .iter()
        .filter_map(|f| {
            let lf = f.to_lowercase();
            let name = lf.rsplit('/').next().unwrap_or(&lf);
            let score = if q.is_empty() || name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if lf.contains(&q) {
                2
            } else {
                return None;
            };
            Some((score, f.len(), f))
        })
        .collect();
    scored.sort();
    scored.into_iter().take(n).map(|(_, _, f)| f).collect()
}

/// `@шлях` у тексті → вміст файлу в кінці запиту (модель не витрачає крок на read).
/// Лише файли всередині проєкту: абсолютні шляхи та `..` назовні (напр. з чужої .damask/commands) ігноруються.
pub fn expand_mentions(cwd: &Path, text: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    let mut parts = String::new();
    let root = cwd.canonicalize().ok();
    for tok in text.split_whitespace() {
        let Some(path) = tok.strip_prefix('@') else { continue };
        let path = path.trim_end_matches([',', '.', ';', ':', ')', '!', '?']);
        if path.is_empty() || seen.iter().any(|p| p == path) {
            continue;
        }
        let full = cwd.join(path);
        let inside = match (&root, full.canonicalize()) {
            (Some(r), Ok(f)) => f.starts_with(r),
            _ => false,
        };
        if !inside {
            continue;
        }
        let Ok(md) = fs::metadata(&full) else { continue };
        if !md.is_file() {
            continue;
        }
        seen.push(path.to_string());
        if md.len() > MENTION_CAP {
            parts.push_str(&format!("\n<file path=\"{path}\">[{} KB — too large to inline; use read with offset/limit]</file>", md.len() / 1024));
            continue;
        }
        match fs::read(&full) {
            Ok(b) if !b.contains(&0) => parts.push_str(&format!("\n<file path=\"{path}\">\n{}\n</file>", String::from_utf8_lossy(&b).trim_end())),
            _ => parts.push_str(&format!("\n<file path=\"{path}\">[binary file]</file>")),
        }
    }
    if parts.is_empty() {
        text.to_string()
    } else {
        format!("{text}{ATTACHED_MARK}{parts}")
    }
}

pub fn global_skills_dir() -> PathBuf {
    crate::config::data_dir().join("skills")
}

/// AGENTS.md (або CLAUDE.md як запасний варіант) з кореня проєкту.
pub fn read_agents(cwd: &Path) -> Option<(PathBuf, String, usize)> {
    for name in ["AGENTS.md", "CLAUDE.md", ".damask/AGENTS.md", ".mk/AGENTS.md"] {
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

/// Скайли: `<cwd>/.damask/skills/*/SKILL.md` (або `.mk/`) + глобальні `%APPDATA%/Damask Harness/skills/*/SKILL.md`.
pub fn find_skills(cwd: &Path) -> Vec<Skill> {
    let mut out = Vec::new();
    for (dir, global) in [(cwd.join(".damask").join("skills"), false), (cwd.join(".mk").join("skills"), false), (global_skills_dir(), true)] {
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

/// AGENTS.md template in the current interface language.
pub fn agents_template() -> &'static str {
    l!(
        "# Agent instructions\n\n\
## Project\n- What it is: \n- Stack: \n\n\
## Commands\n- Build: \n- Tests: \n- Run: \n\n\
## Rules\n- Briefly: code style, prohibitions, what to pay attention to.\n",
        "# Інструкції для агента\n\n\
## Проєкт\n- Що це: \n- Стек: \n\n\
## Команди\n- Збірка: \n- Тести: \n- Запуск: \n\n\
## Правила\n- Коротко: стиль коду, заборони, на що звертати увагу.\n"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFile {
    pub status: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitSummary {
    pub branch: String,
    pub files: Vec<GitFile>,
}

fn git_cmd(cwd: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::tools::CREATE_NO_WINDOW);
    }
    cmd
}

/// Розібрати вивід `git status --porcelain=v1 -b`.
pub fn parse_git_status(raw: &str) -> GitSummary {
    let mut branch = String::new();
    let mut files = Vec::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let rest = rest
                .strip_prefix("No commits yet on ")
                .or_else(|| rest.strip_prefix("Initial commit on "))
                .unwrap_or(rest);
            let head = rest.split("...").next().unwrap_or(rest);
            branch = head.split_whitespace().next().unwrap_or("").to_string();
            continue;
        }
        if line.len() < 4 || line.as_bytes()[2] != b' ' {
            continue;
        }
        let status = line[..2].trim().to_string();
        let raw_path = line[3..].trim();
        let path_part = raw_path
            .split_once(" -> ")
            .map(|(_, new)| new.trim())
            .unwrap_or(raw_path);
        let path = path_part.trim_matches('"').to_string();
        if !path.is_empty() {
            files.push(GitFile { status, path });
        }
    }
    GitSummary { branch, files }
}

/// Поточна гілка та змінені файли (`None`, якщо тека не є git-репозиторієм).
pub fn git_summary(cwd: &Path) -> Option<GitSummary> {
    // quotepath=false: не-ASCII шляхи без вісімкових escape-ів (інакше diff для них порожній)
    let out = git_cmd(cwd)
        .args(["-c", "core.quotepath=false", "status", "--porcelain=v1", "-b"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_git_status(&String::from_utf8_lossy(&out.stdout)))
}

/// Diff для файлу або всього репозиторію (обрізається безпечно до 24 000 байт).
pub fn git_file_diff(cwd: &Path, path: Option<&str>) -> String {
    const DIFF_CAP: usize = 24_000;
    let run_diff = |args: &[&str]| -> Option<(bool, String)> {
        let out = git_cmd(cwd).args(args).output().ok()?;
        Some((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned()))
    };

    let mut diff = match path {
        Some(p) => {
            let mut text = run_diff(&["diff", "HEAD", "--", p])
                .filter(|(ok, s)| *ok && !s.is_empty())
                .map(|(_, s)| s)
                .unwrap_or_default();
            if text.is_empty() {
                if let Some((true, cached)) = run_diff(&["diff", "--cached", "--", p]) {
                    if !cached.is_empty() {
                        text = cached;
                    }
                }
            }
            if text.is_empty() {
                let is_untracked = run_diff(&["ls-files", "--others", "--exclude-standard", "--", p])
                    .is_some_and(|(ok, s)| ok && !s.trim().is_empty());
                if is_untracked {
                    if let Ok(bytes) = fs::read(cwd.join(p)) {
                        if bytes.contains(&0) {
                            text = format!("Binary file {p}");
                        } else {
                            let content = String::from_utf8_lossy(&bytes);
                            let mut preview = format!("--- /dev/null\n+++ b/{p}\n");
                            for (i, line) in content.lines().enumerate() {
                                if i >= 200 {
                                    preview.push_str("... [more lines]\n");
                                    break;
                                }
                                preview.push('+');
                                preview.push_str(line);
                                preview.push('\n');
                            }
                            text = preview;
                        }
                    }
                }
            }
            text
        }
        None => match run_diff(&["diff", "HEAD"]) {
            Some((true, s)) => s,
            _ => run_diff(&["diff", "--cached"]).map(|(_, s)| s).unwrap_or_default(),
        },
    };

    if diff.len() > DIFF_CAP {
        let mut end = DIFF_CAP;
        while end > 0 && !diff.is_char_boundary(end) {
            end -= 1;
        }
        diff.truncate(end);
        diff.push_str("\n... [truncated]");
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_mentions_and_file_matching() {
        let dir = std::env::temp_dir().join("mk_project_cmds");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".mk/commands")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::write(dir.join(".mk/commands/Review.md"), "---\ndescription: код-рев'ю\n---\nЗроби рев'ю $1, фокус: $ARGUMENTS").unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("target/debug/x.rs"), "skip").unwrap();
        let cmds = find_commands(&dir);
        let c = cmds.iter().find(|c| c.name == "review").expect("command");
        assert_eq!(c.description, "код-рев'ю");
        assert_eq!(expand_command(&c.body, "src/a.rs"), "Зроби рев'ю src/a.rs, фокус: src/a.rs");
        assert_eq!(expand_command("Поясни", "це"), "Поясни\n\nце");
        let files = list_files(&dir, 100);
        assert!(files.contains(&"src/main.rs".to_string()));
        assert!(!files.iter().any(|f| f.starts_with("target")));
        assert_eq!(match_files(&files, "mai", 5)[0], "src/main.rs");
        let t = expand_mentions(&dir, "подивись @src/main.rs, будь ласка");
        assert!(t.starts_with("подивись @src/main.rs, будь ласка\n\n[Attached files]"));
        assert!(t.contains("fn main() {}"));
        assert_eq!(expand_mentions(&dir, "лист на @nobody"), "лист на @nobody");
    }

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
    fn expand_command_single_pass() {
        // плейсхолдери в аргументах користувача не розгортаються
        assert_eq!(expand_command("Do: $ARGUMENTS", "pay $5 to $1"), "Do: pay $5 to $1");
        // $10 — не $1 + «0»
        assert_eq!(expand_command("$1 and $10", "a b"), "a and $10");
        // без плейсхолдерів аргументи дописуються, навіть якщо в тілі є «$»
        assert_eq!(expand_command("Costs $ USD", "x"), "Costs $ USD\n\nx");
        assert_eq!(expand_command("$2-$1", "a b"), "b-a");
        assert_eq!(expand_command("Check $1", ""), "Check ");
    }

    #[test]
    fn mentions_stay_inside_project() {
        let base = std::env::temp_dir().join("mk_project_mentions");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("proj")).unwrap();
        fs::write(base.join("secret.txt"), "TOP SECRET").unwrap();
        fs::write(base.join("proj/a.txt"), "inside").unwrap();
        let dir = base.join("proj");
        let abs = base.join("secret.txt").to_string_lossy().to_string();
        let t = expand_mentions(&dir, &format!("@../secret.txt @{abs} @a.txt"));
        assert!(t.contains("inside") && !t.contains("TOP SECRET"), "{t}");
        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn skill_without_frontmatter_uses_first_line() {
        let (n, d) = parse_skill("# Title\n\nDeploys to staging.\n", "deploy");
        assert_eq!((n.as_str(), d.as_str()), ("deploy", "Deploys to staging."));
    }

    #[test]
    fn load_hooks_parses_damask_hooks_json() {
        let dir = std::env::temp_dir().join("mk_project_hooks");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".damask")).unwrap();

        // відсутній файл -> порожній конфіг
        assert_eq!(load_hooks(&dir), HooksConfig::default());

        // невалідний JSON -> порожній конфіг
        fs::write(dir.join(".damask/hooks.json"), "{bad json").unwrap();
        assert_eq!(load_hooks(&dir), HooksConfig::default());

        // валідний конфіг
        fs::write(
            dir.join(".damask/hooks.json"),
            r#"{"pre_tool":[{"tool":"bash","command":"echo pre"}],"post_tool":[{"tool":"write","command":"cargo fmt"}]}"#,
        )
        .unwrap();
        let cfg = load_hooks(&dir);
        assert_eq!(
            cfg.pre_tool,
            vec![HookRule {
                tool: "bash".into(),
                command: "echo pre".into(),
            }]
        );
        assert_eq!(
            cfg.post_tool,
            vec![HookRule {
                tool: "write".into(),
                command: "cargo fmt".into(),
            }]
        );
        let info = ProjectInfo::scan(&dir);
        assert_eq!(info.hooks, cfg);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hooks_trust_is_per_folder_and_per_content() {
        let dir = std::env::temp_dir().join("mk_project_hooks_trust");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::create_dir_all(dir.join("b")).unwrap();
        let store = dir.join("store").join("trusted_hooks.json");
        let hooks = HooksConfig { pre_tool: vec![HookRule { tool: "*".into(), command: "echo hi".into() }], post_tool: vec![] };
        assert!(!hooks_trusted(&store, &dir.join("a"), &hooks), "без файлу довіри — не довірено");
        trust_hooks(&store, &dir.join("a"), &hooks).unwrap();
        assert!(hooks_trusted(&store, &dir.join("a"), &hooks));
        assert!(!hooks_trusted(&store, &dir.join("b"), &hooks), "довіра не переходить на іншу теку");
        let changed = HooksConfig { pre_tool: vec![HookRule { tool: "*".into(), command: "del /q *".into() }], post_tool: vec![] };
        assert!(!hooks_trusted(&store, &dir.join("a"), &changed), "змінений hooks.json треба схвалити знову");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parse_git_status_extracts_branch_and_files() {
        let raw = concat!(
            "## feat/ux-tools...origin/feat/ux-tools [ahead 2]\n",
            " M src/main.rs\n",
            "A  src/new.rs\n",
            "?? untracked.txt\n",
            "R  old.rs -> new.rs\n",
            "M  \"dir/with space.txt\"\n",
        );
        let summary = parse_git_status(raw);
        assert_eq!(summary.branch, "feat/ux-tools");
        assert_eq!(
            summary.files,
            vec![
                GitFile { status: "M".into(), path: "src/main.rs".into() },
                GitFile { status: "A".into(), path: "src/new.rs".into() },
                GitFile { status: "??".into(), path: "untracked.txt".into() },
                GitFile { status: "R".into(), path: "new.rs".into() },
                GitFile { status: "M".into(), path: "dir/with space.txt".into() },
            ]
        );
        assert_eq!(parse_git_status("## main\n").branch, "main");
        assert_eq!(parse_git_status("## HEAD (no branch)\n").branch, "HEAD");
    }
}
