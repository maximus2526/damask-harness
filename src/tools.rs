use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const OUT_CAP: usize = 8000; // обрізання виводу, щоб не пухли токени

fn cap(s: String) -> String {
    if s.len() <= OUT_CAP {
        s
    } else {
        let mut end = OUT_CAP;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}\n…[обрізано {} з {} байт]", &s[..end], s.len() - end, s.len())
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("argument '{key}' відсутній або не рядок"))
}

// --- bash ---------------------------------------------------------------
fn run_bash(args: &Value) -> String {
    let cmd = match str_arg(args, "cmd") {
        Ok(c) => c,
        Err(e) => return e,
    };
    let out = std::process::Command::new("cmd.exe")
        .args(["/C", cmd])
        .output();
    match out {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                text.push_str("\n[stderr]\n");
                text.push_str(&err);
            }
            if !o.status.success() {
                text.push_str(&format!("\n[exit {}]", o.status.code().unwrap_or(-1)));
            }
            if text.trim().is_empty() { "(порожній вивід)".into() } else { cap(text) }
        }
        Err(e) => format!("помилка запуску: {e}"),
    }
}

// --- read ---------------------------------------------------------------
fn run_read(args: &Value) -> String {
    let path = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(1);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(2000);
    // зображення → маркер MEDIA, агент причепить його як image_url частину
    if let Some(mime) = crate::openai::image_mime(path) {
        return format!("[MEDIA:{path}] (зображення {mime})");
    }
    match fs::read_to_string(path) {
        Ok(s) => {
            let lines: Vec<&str> = s.lines().collect();
            let start = (offset.saturating_sub(1)) as usize;
            let chunk: Vec<String> = lines[start..]
                .iter()
                .take(limit as usize)
                .enumerate()
                .map(|(i, l)| format!("{}| {}", start + i + 1, l))
                .collect();
            cap(chunk.join("\n"))
        }
        Err(e) => format!("помилка читання {path}: {e}"),
    }
}

// --- write --------------------------------------------------------------
fn run_write(args: &Value) -> String {
    let path = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let content = match str_arg(args, "content") {
        Ok(c) => c,
        Err(e) => return e,
    };
    if let Some(dir) = Path::new(path).parent() {
        let _ = fs::create_dir_all(dir);
    }
    match fs::File::create(path).and_then(|mut f| f.write_all(content.as_bytes())) {
        Ok(_) => format!("записано {} байт у {path}", content.len()),
        Err(e) => format!("помилка запису: {e}"),
    }
}

// --- edit (точна заміна) ------------------------------------------------
fn run_edit(args: &Value) -> String {
    let path = match str_arg(args, "path") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let old = match str_arg(args, "old_text") {
        Ok(o) => o,
        Err(e) => return e,
    };
    let new = match str_arg(args, "new_text") {
        Ok(n) => n,
        Err(e) => return e,
    };
    match fs::read_to_string(path) {
        Err(e) => format!("помилка читання: {e}"),
        Ok(s) => {
            let count = s.matches(old).count();
            if count == 0 {
                format!("old_text не знайдено у {path}")
            } else if count > 1 {
                format!("old_text зустрічається {count} разів — уточни контекст")
            } else {
                let updated = s.replacen(old, new, 1);
                match fs::write(path, &updated) {
                    Ok(_) => format!("оновлено {path} (1 заміна)"),
                    Err(e) => format!("помилка запису: {e}"),
                }
            }
        }
    }
}

// --- ls -----------------------------------------------------------------
fn run_ls(args: &Value) -> String {
    let path = str_arg(args, "path").unwrap_or(".");
    match fs::read_dir(path) {
        Err(e) => format!("помилка: {e}"),
        Ok(rd) => {
            let mut out: Vec<String> = rd
                .flatten()
                .map(|e| {
                    let kind = if e.path().is_dir() { "d" } else { "f" };
                    format!("{kind} {}", e.file_name().to_string_lossy())
                })
                .collect();
            out.sort();
            cap(out.join("\n"))
        }
    }
}

// --- grep ---------------------------------------------------------------
fn run_grep(args: &Value) -> String {
    let pattern = match str_arg(args, "pattern") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let root = str_arg(args, "path").unwrap_or(".").to_string();
    let mut hits = Vec::new();
    let mut stack = vec![PathBuf::from(&root)];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if hits.len() >= 200 {
                break;
            }
            if path.is_dir() {
                let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
                if name != "target" && name != ".git" && name != "node_modules" {
                    stack.push(path);
                }
            } else if let Ok(s) = fs::read_to_string(&path) {
                for (i, line) in s.lines().enumerate() {
                    if line.contains(pattern) {
                        hits.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                        if hits.len() >= 200 {
                            break;
                        }
                    }
                }
            }
        }
    }
    if hits.is_empty() {
        "нічого не знайдено".into()
    } else {
        cap(hits.join("\n"))
    }
}

/// Виконати вбудований тул. Повертає текст для message role=tool.
pub fn run(name: &str, args: &Value) -> String {
    match name {
        "bash" => run_bash(args),
        "read" => run_read(args),
        "write" => run_write(args),
        "edit" => run_edit(args),
        "ls" => run_ls(args),
        "grep" => run_grep(args),
        other => format!("невідома команда '{other}'"),
    }
}

/// Стислі JSON-схеми для tools API (мінімум токенів на кожен виклик).
pub fn builtin_defs() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "bash",
            "Виконати команду в cmd.exe; повертає stdout/stderr.",
            json!({"type":"object","properties":{"cmd":{"type":"string"}},"required":["cmd"]}),
        ),
        (
            "read",
            "Прочитати файл (нумеровані рядки).",
            json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer"},"limit":{"type":"integer"}},"required":["path"]}),
        ),
        (
            "write",
            "Записати файл (перезапис; створює теки).",
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        ),
        (
            "edit",
            "Точна заміна old_text→new_text; old_text має бути унікальним.",
            json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"}},"required":["path","old_text","new_text"]}),
        ),
        (
            "ls",
            "Списати файли теки.",
            json!({"type":"object","properties":{"path":{"type":"string"}}}),
        ),
        (
            "grep",
            "Пошук підрядка у файлах рекурсивно.",
            json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"}},"required":["pattern"]}),
        ),
    ]
}

/// Стисла системна інструкція (економія токенів порівняно з повним pi-промптом).
pub fn system_prompt() -> String {
    concat!(
        "Ti — агент-кодер у локальному харнесі MK.\n",
        "Правила:\n",
        "- Для змін коду використовуй тули read/edit/write замість виводу цілих файлів у відповідь.\n",
        "- bash — лише shell-команди (cmd.exe). Шляхи — відносні.\n",
        "- edit: old_text має бути унікальним фрагментом з файлу.\n",
        "- Кожного разу, коли є наступний крок, викликай тул. Коли задачу завершено — відповідай текстом без тулів і коротко підсумуй.\n",
        "- Не вигадуй результат тула — чекай його.\n",
    )
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_then_read_then_edit_roundtrip() {
        let dir = std::env::temp_dir().join("mk_harness_tools_test");
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("a.txt");
        let p = file.to_string_lossy().to_string();

        let r = run("write", &json!({"path": p, "content": "one\ntwo\nthree"}));
        assert!(r.starts_with("записано"), "{r}");

        let r = run("read", &json!({"path": p, "offset": 2, "limit": 1}));
        assert!(r.contains("2| two"), "{r}");

        let r = run("edit", &json!({"path": p, "old_text": "two", "new_text": "TWO"}));
        assert!(r.contains("1 заміна"), "{r}");
        let content = fs::read_to_string(&file).unwrap();
        assert_eq!(content, "one\nTWO\nthree");

        let r = run("edit", &json!({"path": p, "old_text": "nope", "new_text": "x"}));
        assert!(r.contains("не знайдено"), "{r}");

        let r = run("ls", &json!({"path": dir.to_string_lossy()}));
        assert!(r.contains("f a.txt"), "{r}");

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bash_runs_and_reports() {
        let r = run("bash", &json!({"cmd": "echo hello_mk"}));
        assert!(r.contains("hello_mk"), "{r}");
    }

    #[test]
    fn grep_finds_line() {
        let dir = std::env::temp_dir().join("mk_harness_grep_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("x.txt"), "aaa\nneedle here\n").unwrap();
        let r = run("grep", &json!({"pattern": "needle", "path": dir.to_string_lossy()}));
        assert!(r.contains("x.txt:2"), "{r}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn defs_are_json_objects() {
        for (_, _, params) in builtin_defs() {
            assert_eq!(params["type"], "object");
        }
    }
}
